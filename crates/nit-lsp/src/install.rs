//! Installing a language server nit knows, when the reviewer asks: the command comes from its
//! adapter, never from the page or the branch under review, and runs outside the checkout. It
//! runs on when the page goes, so what it is doing, or why it failed, is kept here for the status.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use crate::adapters::{home, runnable, Adapter};
use crate::{forget, kill_group, lock, RUNNING};

/// How long an install may take: Homebrew's llvm is a large download.
const INSTALL_WITHIN: Duration = Duration::from_mins(MINUTES);
const MINUTES: u64 = 30;

enum Install {
    Running,
    /// Why the last one failed, until the next.
    Failed(String),
}

/// By adapter: a server is installed for the whole machine, whichever review asked.
static INSTALLS: Mutex<BTreeMap<&'static str, Install>> = Mutex::new(BTreeMap::new());

pub(super) fn running(id: &str) -> bool {
    matches!(lock(&INSTALLS).get(id), Some(Install::Running))
}

/// Whether any server is being installed: a nit that went now would end it halfway.
#[must_use]
pub fn installing() -> bool {
    lock(&INSTALLS)
        .values()
        .any(|i| matches!(i, Install::Running))
}

pub(super) fn failure(id: &str) -> Option<String> {
    match lock(&INSTALLS).get(id) {
        Some(Install::Failed(why)) => Some(why.clone()),
        _ => None,
    }
}

/// Starts installing `adapter`'s server, unless that is under way already (false). `ended` hears
/// why it failed, or nothing.
pub(super) fn start(
    adapter: &Adapter,
    root: &Path,
    ended: impl FnOnce(Option<&str>) + Send + 'static,
) -> bool {
    let before = lock(&INSTALLS).insert(adapter.id, Install::Running);
    if matches!(before, Some(Install::Running)) {
        return false;
    }
    let (adapter, root) = (adapter.clone(), root.to_owned());
    tokio::spawn(async move {
        let failed = match run(adapter.install_command, &root).await {
            Err(why) => Some(why),
            Ok(()) if (adapter.find)(&root).is_empty() => {
                Some("It installed, but it isn't on your PATH, so nit can't find it.".to_owned())
            }
            Ok(()) => None,
        };
        ended(failed.as_deref());
        let mut installs = lock(&INSTALLS);
        match failed {
            Some(why) => installs.insert(adapter.id, Install::Failed(why)),
            None => installs.remove(adapter.id),
        };
    });
    true
}

async fn run(install: &str, root: &Path) -> Result<(), String> {
    let mut words = install.split_whitespace();
    let name = words.next().unwrap_or_default();
    let program = runnable(root, name).map_err(|why| format!("{why}."))?;
    // Your home, not the checkout: npm, pip, go and rustup read settings where they run, and the
    // branch's could change what is installed.
    let at = Some(home()).filter(|h| h.is_dir());
    let child = tokio::process::Command::new(&program)
        .args(words)
        .current_dir(at.unwrap_or_else(|| PathBuf::from("/")))
        .env("NONINTERACTIVE", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{name} didn't start: {e}."))?;
    let pid = child.id();
    lock(&RUNNING).extend(pid);
    let ended = tokio::time::timeout(INSTALL_WITHIN, child.wait_with_output()).await;
    if let Some(pid) = pid {
        if ended.is_err() {
            // With whatever it started.
            kill_group(pid);
        }
        forget(pid);
    }
    let Ok(ended) = ended else {
        return Err(format!(
            "It took over {MINUTES} minutes, so nit stopped it."
        ));
    };
    let output = ended.map_err(|e| format!("{name} couldn't be followed: {e}."))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!("It didn't install: {}", reason(&output)))
}

/// The line that says why: the first one that calls itself an error (pip and npm end on a hint or
/// a log's path), else the last.
fn reason(output: &Output) -> String {
    let said = if output.stderr.trim_ascii().is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    let said = String::from_utf8_lossy(said);
    let mut lines = said.lines().map(str::trim).filter(|l| !l.is_empty());
    let error = lines.clone().find(|l| {
        l.trim_start_matches("npm ")
            .to_ascii_lowercase()
            .starts_with("err")
    });
    error
        .or_else(|| lines.next_back())
        .unwrap_or("it gave no reason")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::{command, java, Command};

    fn nowhere(_: &Path) -> Vec<Command> {
        Vec::new()
    }

    fn found(_: &Path) -> Vec<Command> {
        vec![command("/bin/sh".into(), &[], "--version")]
    }

    /// Runs `install_command` to its end; why it failed, if it did.
    async fn install(
        id: &'static str,
        install_command: &'static str,
        find: fn(&Path) -> Vec<Command>,
    ) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        let adapter = Adapter {
            id,
            install_command,
            find,
            ..java()
        };
        let (say, said) = std::sync::mpsc::channel();
        let ended = move |why: Option<&str>| say.send(why.map(str::to_owned)).unwrap();
        assert!(start(&adapter, dir.path(), ended));
        assert!(running(id), "said at once, before the command has run");
        assert!(installing());
        assert!(!start(&adapter, dir.path(), |_| ()), "one at a time");
        assert_eq!(failure(id), None);
        for _ in 0..400 {
            if !running(id) {
                assert_eq!(said.try_recv().unwrap(), failure(id), "and told once");
                return failure(id);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{install_command} never ended");
    }

    #[tokio::test]
    async fn an_install_that_leaves_a_server_nit_finds_leaves_nothing_to_say() {
        assert_eq!(install("t-ok", "true", found).await, None);
    }

    #[tokio::test]
    async fn an_install_that_fails_says_why_until_the_next_try() {
        let why = install("t-tool", "no-such-tool-for-nit install x", nowhere).await;
        assert_eq!(
            why.as_deref(),
            Some("no-such-tool-for-nit isn't on your PATH.")
        );
        let why = install("t-fails", "ls /no/such/folder", nowhere).await;
        assert!(why.unwrap().starts_with("It didn't install: ls: "));
        let why = install("t-lost", "true", nowhere).await;
        assert!(why.unwrap().contains("nit can't find it"));
        assert_eq!(install("t-lost", "true", found).await, None);
    }

    #[test]
    fn the_reason_is_the_error_not_the_hint_after_it() {
        use std::os::unix::process::ExitStatusExt;
        let said = |stdout: &str, stderr: &str| {
            reason(&Output {
                status: std::process::ExitStatus::from_raw(256),
                stdout: stdout.into(),
                stderr: stderr.into(),
            })
        };
        assert_eq!(
            said(
                "",
                "Collecting x\nerror: externally-managed-environment\n\nhint: See PEP 668\n"
            ),
            "error: externally-managed-environment"
        );
        assert_eq!(
            said(
                "",
                "npm error code EACCES\nnpm error A complete log of this run is in: x.log\n"
            ),
            "npm error code EACCES"
        );
        assert_eq!(said("working\nno network\n", " \n"), "no network");
        assert_eq!(said("", ""), "it gave no reason");
    }
}
