//! How a process reaches the daemon (`daemon.rs`): one JSON line asked over its socket and one
//! answered, and finding it, starting it, stopping it and starting another in its place.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::this_nit::{build, files, last_lines, socket};
use nit_app::error::{explained, NitError};
use nit_app::store::{home, private_data_dir};

/// What a process asks the daemon, one per connection. Each is answered with the reply its line
/// names, or `{"error": NitError}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Request {
    /// [`Hello`].
    Hello,
    /// `{"ok": true}`, then the daemon stops.
    Stop,
    /// [`Status`].
    Status,
    /// [`Reviews`].
    Reviews,
    /// [`Linked`]: a link that signs a browser in, then lands on `to`.
    Link { to: String },
    /// `{"ok": true}`: `nit --debug`, the daemon says more while a terminal watches.
    Debug { on: bool },
    /// [`Opened`]: the review `nit [arg]` means in `cwd`. `pr` and `checkout` are the asking
    /// run's own (`NIT_PR`, its checkout command): the daemon's environment is the one it was
    /// started in.
    Open {
        cwd: PathBuf,
        arg: Option<String>,
        pr: Option<u64>,
        checkout: Option<String>,
    },
    /// [`About`] the review `id`, just opened; `behind` is said first.
    About { id: String, behind: Option<String> },
    /// [`Tools`]: those of the review `target` names, as `nit <target>` would, in `cwd`. For a
    /// folder (`target` none), `base` compares its branch against that branch or commit, and
    /// `branch` says which branch it must have checked out.
    Mcp {
        cwd: PathBuf,
        target: Option<String>,
        #[serde(default)]
        base: Option<String>,
        #[serde(default)]
        branch: Option<String>,
    },
}

/// A review open in nit, as the replies name it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewSummary {
    pub folder: PathBuf,
    pub branch: String,
    pub base: String,
    pub pr: Option<u64>,
    pub title: Option<String>,
    /// How many pages show it.
    pub pages: usize,
}

/// Every review open in nit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reviews {
    pub reviews: Vec<ReviewSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Linked {
    pub url: String,
}

/// The daemon for `nit status`: how it runs, and its reviews.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub reviews: Vec<Running>,
    pub port: u16,
    pub pid: u32,
    /// It runs as a login service.
    pub service: bool,
}

/// A review the daemon serves: its address, and since when.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Running {
    pub url: String,
    pub opened_at: i64,
    #[serde(flatten)]
    pub review: ReviewSummary,
}

/// The review `nit [target]` opened, and why its checkout is behind its pull request, if it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opened {
    pub review: OpenedReview,
    pub behind: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenedReview {
    pub id: String,
    pub url: String,
    /// [`Linked::url`] for it.
    pub link: String,
    #[serde(flatten)]
    pub summary: ReviewSummary,
}

/// How much there is to read in a review, and what won't work, as `[line, [detail…]]` each.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    pub files: usize,
    pub add: u64,
    pub del: u64,
    pub notices: Vec<(String, Vec<String>)>,
}

/// Where `nit mcp` reaches a review's tools, and what the review is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tools {
    pub url: String,
    pub token: String,
    pub review: Described,
}

/// A review as an agent is told of it: where, what, how big, and anything to know first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Described {
    #[serde(flatten)]
    pub summary: ReviewSummary,
    /// The pull request's, to check the change against.
    pub description: Option<String>,
    pub files: usize,
    pub changed: Vec<Changed>,
    pub behind: Option<String>,
    /// Set for a pull request in a worktree that already had its branch (not one nit made).
    pub worktree: Option<Worktree>,
}

/// A changed file, for an agent to choose what to read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Changed {
    pub path: String,
    /// Its name before a rename.
    pub from: Option<String>,
    pub add: u32,
    pub del: u32,
    pub how: How,
    /// A new dated file that sorts before this, the newest of its folder on the base: a
    /// migration that would run out of order.
    pub before: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    New,
    Deleted,
    Renamed,
    #[default]
    Changed,
}

/// What a worktree that already had the branch holds: someone's work, not the pull request's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Worktree {
    pub uncommitted: usize,
    pub untracked: usize,
}

/// One request to the daemon and the line it answers with.
async fn ask(request: &Request) -> std::io::Result<String> {
    let stream = tokio::net::UnixStream::connect(socket()?).await?;
    let (read, mut write) = stream.into_split();
    let line = serde_json::to_string(request).map_err(std::io::Error::other)?;
    write.write_all(format!("{line}\n").as_bytes()).await?;
    let mut line = String::new();
    BufReader::new(read).read_line(&mut line).await?;
    Ok(line)
}

/// The reply the daemon's `line` holds, or the error it explains. Every reply reads a missing
/// field as empty, so the error is looked for first.
fn reply<T: DeserializeOwned>(line: &str) -> anyhow::Result<T> {
    let reply: Value = serde_json::from_str(line)?;
    if let Some(e) = reply.get("error") {
        let said = serde_json::from_value(e.clone())
            .unwrap_or_else(|_| NitError::new(e.to_string(), None, None));
        return Err(said.into());
    }
    Ok(serde_json::from_value(reply)?)
}

/// [`answered`] for a thread with no runtime (the menu bar's), giving up after five seconds.
///
/// # Errors
/// As [`answered`], or when the daemon takes longer.
#[cfg(target_os = "macos")]
pub fn ask_blocking<T: DeserializeOwned>(request: &Request) -> anyhow::Result<T> {
    use std::io::{BufRead, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(socket()?)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    writeln!(stream, "{}", serde_json::to_string(request)?)?;
    let mut line = String::new();
    std::io::BufReader::new(stream).read_line(&mut line)?;
    reply(&line)
}

/// What the daemon answers `request` with, or the error it explains.
///
/// # Errors
/// When no daemon answers, it refused, or its answer isn't the reply `request` names.
pub async fn answered<T: DeserializeOwned>(request: &Request) -> anyhow::Result<T> {
    reply(&ask(request).await?)
}

/// What the daemon answers `hello` with. A daemon of an older build may leave a field out: it
/// reads as empty, and the daemon as another build.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    pub build: String,
    pub version: String,
    pub pid: u32,
    pub port: u16,
    /// It runs as a login service.
    pub service: bool,
}

/// The daemon's hello, if one answers soon.
pub async fn hello() -> Option<Hello> {
    tokio::time::timeout(Duration::from_secs(2), answered(&Request::Hello))
        .await
        .ok()?
        .ok()
}

/// Whether the daemon's lock is free: no daemon is running, or one is on its way out.
fn lock_free() -> bool {
    let Ok(file) = std::fs::OpenOptions::new().write(true).open(files().lock) else {
        return true;
    };
    file.try_lock().is_ok()
}

/// Starts `exe` with `args` (a daemon) in the background: its own process group (a ⌃C here
/// doesn't reach it), its output in the log.
///
/// # Errors
/// When the log can't be opened or the program started.
pub fn start(exe: &Path, args: &[&str]) -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt;
    private_data_dir()?;
    let log_path = files().log;
    // One older log is kept.
    if std::fs::metadata(&log_path).is_ok_and(|m| m.len() > 5 * 1024 * 1024) {
        let _ = std::fs::rename(&log_path, log_path.with_extension("log.1"));
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    std::process::Command::new(exe)
        .args(args)
        .current_dir(home())
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0)
        .spawn()?;
    Ok(())
}

/// Asks the daemon to stop and waits until it has (ten seconds at most). False when none ran.
pub async fn stop_and_wait() -> bool {
    if ask(&Request::Stop).await.is_err() {
        return false;
    }
    for _ in 0..200 {
        if lock_free() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    true
}

/// The `PATH` of the shell nit was last run from: what a nit started by its app or at login, which
/// have the system's short one, finds git, the agents and the language servers with.
#[must_use]
pub fn shell_path() -> String {
    std::fs::read_to_string(shell_path_file())
        .ok()
        .filter(|p| !p.is_empty())
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default()
}

fn shell_path_file() -> PathBuf {
    nit_app::store::data_dir().join("path")
}

/// Keeps this shell's `PATH` for [`shell_path`].
pub fn keep_shell_path() {
    let Ok(path) = std::env::var("PATH") else {
        return;
    };
    if std::fs::read_to_string(shell_path_file()).ok().as_deref() != Some(&path) {
        let _ = private_data_dir();
        // Without it nit started by its app has the system's PATH, as before.
        let _ = std::fs::write(shell_path_file(), path);
    }
}

/// The daemon's hello, starting one (or replacing one from another build) when needed; and
/// whether it was started now.
///
/// # Errors
/// Explained, when the daemon doesn't come up.
pub async fn connect_or_start() -> anyhow::Result<(Hello, bool)> {
    connect_or_start_as(false).await
}

/// The daemon's hello, whichever build it is; one is started only when none is running, and
/// whether it was started now. For `nit mcp`: an agent's server started by an older or newer nit
/// uses the nit you run, and never stops it. `nit restart` and `nit update` switch builds.
///
/// # Errors
/// Explained, when the daemon doesn't come up.
pub async fn connect_or_use() -> anyhow::Result<(Hello, bool)> {
    match hello().await {
        Some(h) => Ok((h, false)),
        None => connect_or_start().await,
    }
}

/// How a daemon is started in place of one that ran as a login service, or didn't: a login
/// service stays one (it stays up until stopped), whoever replaces it.
fn daemon_args(service: bool) -> &'static [&'static str] {
    if service {
        &["daemon", "--service"]
    } else {
        &["daemon"]
    }
}

/// The log's last few lines, as a failure to start says them.
fn last_said() -> Option<String> {
    Some(last_lines(&files().log, 5)).filter(|t| !t.is_empty())
}

/// [`connect_or_start`], where a daemon started now takes the place of one that was (`service`)
/// or wasn't a login service. One replaced here for being another build says which it was.
async fn connect_or_start_as(service: bool) -> anyhow::Result<(Hello, bool)> {
    let mine = build();
    let mut service = service;
    match hello().await {
        Some(h) if h.build == mine => return Ok((h, false)),
        // Another build (nit was updated or rebuilt): this one takes over.
        Some(h) => {
            service = service || h.service;
            stop_and_wait().await;
        }
        None => {}
    }
    start(&std::env::current_exe()?, daemon_args(service))?;
    for _ in 0..1500 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        if let Some(h) = hello().await {
            if h.build == mine {
                return Ok((h, true));
            }
        }
    }
    Err(explained(
        "nit's server didn't start",
        last_said(),
        "See what it said with nit logs.",
    ))
}

/// Stops the daemon and starts this nit's in its place: a login service again, if it was one.
///
/// # Errors
/// Explained, when the new daemon doesn't come up.
pub async fn restart() -> anyhow::Result<()> {
    let service = hello().await.is_some_and(|h| h.service);
    stop_and_wait().await;
    connect_or_start_as(service).await?;
    Ok(())
}

/// After `nit update`: stops the server from before it, if one is running, and starts the newly
/// installed nit (`exe`) in its place, a login service again if it was one. Says whether a server
/// was replaced. The new nit is started by its own path, not this one's: a Homebrew upgrade puts
/// it in a folder of its own, and this nit's folder may be the old version's, or gone.
///
/// # Errors
/// When the new nit's server doesn't answer: the old one is stopped, and the next `nit` starts it.
pub async fn restart_after_update(exe: &Path) -> anyhow::Result<bool> {
    let Some(old) = hello().await else {
        return Ok(false);
    };
    stop_and_wait().await;
    start(exe, daemon_args(old.service))?;
    // Anything that answers now is the new nit: the old one has stopped. Its build is not this
    // process's, which is still the old version.
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if hello().await.is_some_and(|h| h.build != old.build) {
            return Ok(true);
        }
    }
    Err(explained(
        "The new nit's server didn't start",
        last_said(),
        "Run nit to start it, or see what it said with nit logs.",
    ))
}

/// The reviews the daemon has open, for `nit status`; `None` when it isn't running.
pub async fn status() -> Option<Status> {
    answered(&Request::Status).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_reply_is_the_error_not_an_empty_reply() {
        let refused = r#"{"error": {"title": "That review is gone.", "hint": "Open it again."}}"#;
        let e = reply::<Linked>(refused).unwrap_err();
        assert_eq!(
            e.downcast_ref::<NitError>(),
            Some(&NitError::new(
                "That review is gone.",
                None,
                Some("Open it again.".into())
            ))
        );
        let said = reply::<Linked>(r#"{"error": "no"}"#).unwrap_err();
        assert!(said.to_string().contains("no"), "{said}");
        let linked: Linked = reply(r#"{"url": "http://localhost/x"}"#).unwrap();
        assert_eq!(linked.url, "http://localhost/x");
        assert!(reply::<Linked>("").is_err(), "no answer isn't an empty one");
    }

    #[test]
    fn a_login_service_that_is_replaced_stays_one() {
        assert_eq!(daemon_args(true), ["daemon", "--service"]);
        assert_eq!(daemon_args(false), ["daemon"]);
    }
}
