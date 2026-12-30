//! Running one program for a plugin command: no shell, in the review's checkout or a folder
//! inside it, with a time limit and a cap on what it may print.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::repo::Repo;

/// What one program may print on each stream before the rest is dropped.
const MAX_OUTPUT: u64 = 1 << 20;
/// The longest a plugin's program may run unless it asks for less.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest a plugin may ask for.
const MAX_TIMEOUT: Duration = Duration::from_secs(30);

/// A program to run.
pub(crate) struct Exec {
    pub program: String,
    pub args: Vec<String>,
    /// A folder inside the checkout; none is the checkout itself.
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
}

/// How a program ended, or why it couldn't be run.
pub(crate) struct Output {
    pub code: Option<i64>,
    pub stdout: String,
    pub stderr: String,
    pub error: Option<String>,
}

/// Runs `spec` in the checkout at `root`.
pub(crate) async fn run(root: &str, spec: Exec) -> Output {
    let cwd = match folder(root, spec.cwd.as_deref()) {
        Ok(cwd) => cwd,
        Err(e) => {
            return Output {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                error: Some(e),
            }
        }
    };
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(cwd)
        .envs(spec.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Output {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                error: Some(format!("couldn't run {}: {e}", spec.program)),
            };
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return Output {
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            error: Some("couldn't read the program's output".into()),
        };
    };
    let Some(stderr) = child.stderr.take() else {
        return Output {
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            error: Some("couldn't read the program's errors".into()),
        };
    };
    let timeout = spec.timeout.min(MAX_TIMEOUT);
    let work = async move {
        let (read_out, read_err, waited) =
            tokio::join!(read_capped(stdout), read_capped(stderr), child.wait(),);
        let (out_res, out) = read_out;
        let (err_res, err) = read_err;
        let mut error = None;
        for read in [out_res, err_res] {
            if let Err(e) = read {
                error.get_or_insert_with(|| format!("couldn't read the program's output: {e}"));
            }
        }
        (waited, out, err, error)
    };
    match tokio::time::timeout(timeout, work).await {
        Ok((Ok(status), out, err, error)) => Output {
            code: status.code().map(i64::from),
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
            error,
        },
        Ok((Err(e), out, err, _)) => Output {
            code: None,
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
            error: Some(format!("the program couldn't be waited for: {e}")),
        },
        Err(_) => Output {
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            error: Some(format!(
                "{} took longer than {:.1} s, so nit stopped it",
                spec.program,
                timeout.as_secs_f64()
            )),
        },
    }
}

/// Reads what a stream prints, at most [`MAX_OUTPUT`] bytes.
async fn read_capped<R: tokio::io::AsyncRead + Unpin>(
    stream: R,
) -> (std::io::Result<usize>, Vec<u8>) {
    let mut buf = Vec::new();
    let read = stream.take(MAX_OUTPUT).read_to_end(&mut buf).await;
    (read, buf)
}

/// The folder `cwd` names inside `root`: the checkout itself when none or `.`.
fn folder(root: &str, cwd: Option<&str>) -> Result<std::path::PathBuf, String> {
    let repo = Repo::new(root)?;
    match cwd {
        None | Some("" | ".") => Ok(repo.root()),
        Some(relative) => {
            let folder = repo.subdir(relative)?;
            Ok(folder)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exec(program: &str, args: &[&str]) -> Exec {
        Exec {
            program: program.into(),
            args: args.iter().map(|s| (*s).to_string()).collect(),
            cwd: None,
            env: vec![],
            timeout: Duration::from_secs(5),
        }
    }

    #[tokio::test]
    async fn runs_a_program_without_a_shell_and_captures_both_streams() {
        let dir = tempfile::tempdir().unwrap();
        let out = run(
            dir.path().to_str().unwrap(),
            exec("sh", &["-c", "printf out; printf err >&2; exit 3"]),
        )
        .await;
        assert_eq!(out.code, Some(3));
        assert_eq!(out.stdout, "out");
        assert_eq!(out.stderr, "err");
        assert_eq!(out.error, None);
    }

    #[tokio::test]
    async fn a_missing_program_and_a_timeout_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let missing = run(root, exec("no-such-program-for-nit", &[])).await;
        assert_eq!(missing.code, None);
        assert!(missing
            .error
            .unwrap()
            .contains("couldn't run no-such-program-for-nit"));
        let mut slow = exec("sh", &["-c", "sleep 2"]);
        slow.timeout = Duration::from_millis(50);
        let stopped = run(root, slow).await;
        assert_eq!(stopped.code, None);
        assert!(stopped.error.unwrap().contains("took longer"));
    }

    #[tokio::test]
    async fn a_folder_outside_the_checkout_is_refused_and_one_inside_is_used() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let root = dir.path().to_str().unwrap();
        let mut outside = exec("true", &[]);
        outside.cwd = Some("../".into());
        assert!(run(root, outside).await.error.is_some());
        let mut inside = exec("pwd", &[]);
        inside.cwd = Some("sub".into());
        let out = run(root, inside).await;
        assert_eq!(out.code, Some(0));
        assert!(out.stdout.trim().ends_with("/sub"), "{}", out.stdout);
    }
}
