//! The user's commands (checkout, editor), layered from config.toml, the repository's own file
//! (`nit.toml` or `.nit/config.toml`) and the environment (`nit_app::conf` holds the rest of
//! config.toml). The plug points a config can set are shell commands nit runs instead of its
//! built-ins.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};

use crate::project;
use nit_app::conf::file::user_config_path;
use nit_app::term;

const COMMANDS: [&str; 2] = ["checkout", "editor"];

/// A command and which layer set it, so nit can say where it came from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "ConfiguredCommand")
)]
pub struct Configured {
    pub run: String,
    pub from: String,
}

type Commands = BTreeMap<&'static str, Configured>;

/// `[commands]` from one layer's TOML; anything malformed is skipped with a warning, never fatal.
fn commands_in(text: &str, from: &str) -> Commands {
    let mut found = Commands::new();
    let parsed = match text.parse::<toml::Table>() {
        Ok(parsed) => parsed,
        Err(e) => {
            term::warn(&format!("ignoring {from}: {}", e.message()));
            return found;
        }
    };
    let Some(table) = parsed.get("commands") else {
        return found;
    };
    let Some(table) = table.as_table() else {
        term::warn(&format!("ignoring [commands] in {from}: it isn't a table"));
        return found;
    };
    for (name, run) in table {
        let Some(known) = COMMANDS.into_iter().find(|c| c == name) else {
            term::warn(&format!(
                "{from}: unknown command \"{name}\" (known: {})",
                COMMANDS.join(", ")
            ));
            continue;
        };
        match run.as_str().filter(|r| !r.trim().is_empty()) {
            Some(run) => {
                found.insert(
                    known,
                    Configured {
                        run: run.to_owned(),
                        from: from.to_owned(),
                    },
                );
            }
            None => term::warn(&format!("{from}: commands.{name} must be a command string")),
        }
    }
    found
}

/// Whether the file sets `[commands]`, which a file git tracks may not: a pull request could
/// commit one and run a command on the reviewer's machine.
fn sets_commands(text: &str) -> bool {
    text.parse::<toml::Table>()
        .is_ok_and(|t| t.contains_key("commands"))
}

/// Commands for the repo at `root`, layered, later winning:
/// 1. ~/.config/nit/config.toml: yours, every repo
/// 2. the repository's own file (`nit.toml` or `.nit/config.toml`): yours, this repo, only when
///    git doesn't track it, since a pull request could otherwise run a command on your machine
/// 3. `NIT_COMMANDS_<NAME>` environment variables: this run
async fn load_commands(root: Option<&Path>) -> Commands {
    let mut commands = Commands::new();

    let user = user_config_path();
    if let Ok(text) = std::fs::read_to_string(&user) {
        commands.extend(commands_in(&text, &term::tilde(&user)));
    }

    // A repository's own file, when there's one git doesn't track. A file git tracks may set file
    // categories only, so its `[commands]` are ignored, said at least once.
    if let Some(root) = root {
        if let Some(found) = project::find(root).await {
            if let Ok(text) = std::fs::read_to_string(&found.path) {
                let from = format!("{} in {}", found.name, term::tilde(&found.root));
                if crate::git::tracked(&found.root, found.name) {
                    if sets_commands(&text) {
                        term::warn(&format!(
                            "ignoring [commands] in {from}: a committed file may set file categories only"
                        ));
                    }
                } else {
                    commands.extend(commands_in(&text, &from));
                }
            }
        }
    }

    for name in COMMANDS {
        let key = format!("NIT_COMMANDS_{}", name.to_uppercase());
        if let Ok(run) = std::env::var(&key) {
            if !run.trim().is_empty() {
                commands.insert(name, Configured { run, from: key });
            }
        }
    }
    commands
}

/// Your config file, parsed; an empty table when there's none.
fn user_config() -> Result<toml::Table, String> {
    match std::fs::read_to_string(user_config_path()) {
        Ok(text) => text
            .parse::<toml::Table>()
            .map_err(|e| e.message().to_owned()),
        Err(_) => Ok(toml::Table::new()),
    }
}

/// The commands as configured, for Settings: your config file, and each command in it.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CommandSettings {
    file: String,
    /// The file parses: nit edits it in place, so only one that doesn't can't be written.
    editable: bool,
    checkout: CommandSetting,
    editor: CommandSetting,
    /// Said when the repository's own file can't be used for commands: a committed one, or both
    /// names at once.
    repo_note: Option<String>,
}

/// A command: the value in your config file, and the one in effect here with where it's from.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct CommandSetting {
    yours: Option<String>,
    effective: Option<Configured>,
}

/// [`CommandSettings`], yours (the user file) and the ones in effect in `root`.
#[must_use]
pub async fn command_settings(root: Option<&Path>) -> Value {
    let parsed = user_config().unwrap_or_default();
    let yours = parsed.get("commands").and_then(toml::Value::as_table);
    let mut effective = load_commands(root).await;
    let repo_note = match root {
        Some(root) => repo_note(root).await,
        None => None,
    };
    let mut one = |name: &str| CommandSetting {
        yours: (yours
            .and_then(|y| y.get(name))
            .and_then(toml::Value::as_str))
        .map(str::to_owned),
        effective: effective.remove(name),
    };
    json!(CommandSettings {
        file: term::tilde(&user_config_path()),
        editable: user_config().is_ok(),
        checkout: one("checkout"),
        editor: one("editor"),
        repo_note,
    })
}

/// What Settings says about the repository's own file: both names at once, or a committed file
/// whose `[commands]` nit ignores. `None` when the file is used, or there isn't one.
async fn repo_note(root: &Path) -> Option<String> {
    let Some(found) = project::find(root).await else {
        if root.join(project::FILE).is_file() && root.join(project::ROOT_FILE).is_file() {
            return Some(format!(
                "both {} and {} exist here: remove one",
                project::ROOT_FILE,
                project::FILE
            ));
        }
        return None;
    };
    if !crate::git::tracked(&found.root, found.name) {
        return None;
    }
    let Ok(text) = std::fs::read_to_string(&found.path) else {
        return None;
    };
    sets_commands(&text).then(|| {
        format!(
            "{} is committed, so its [commands] are ignored: only file categories may be committed",
            found.name
        )
    })
}

/// Saves the user's own commands into config.toml, beside everything else in it. `patch` holds
/// `checkout` and/or `editor`, each a string or null; null or "" removes it.
///
/// # Errors
/// When a name is unknown or the file can't be written, with a message for the page.
pub fn save_user_commands(
    file: &nit_app::conf::file::ConfigFile,
    store: &nit_app::store::Store,
    patch: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    let mut pairs = Vec::new();
    for (name, run) in patch {
        let Some(known) = COMMANDS.into_iter().find(|c| c == name) else {
            return Err(format!("unknown command \"{name}\""));
        };
        let run = run.as_str().map(str::trim).filter(|r| !r.is_empty());
        pairs.push((known, run.map_or(Value::Null, Value::from)));
    }
    let keys: Vec<(String, Value)> = pairs
        .into_iter()
        .map(|(name, v)| (format!("commands.{name}"), v))
        .collect();
    for (key, v) in &keys {
        file.set(store, key, v)?;
    }
    Ok(())
}

/// `{name}` at the start of `s`, when it names one of `values`.
fn placeholder<'a>(s: &str, values: &'a [(&str, &str)]) -> Option<(usize, &'a str)> {
    let rest = s.strip_prefix('{')?;
    let end = rest.find('}')?;
    let name = &rest[..end];
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    values
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| (end + 2, *v))
}

/// Puts values into a shell command's `{name}` placeholders, escaped for where each one sits:
/// inside "double quotes", inside 'single quotes', or bare (then single-quoted). So `zed {file}`,
/// `cursor -g "{file}:{line}"` and `vim '{file}'` all pass the path as one argument.
fn fill_command(cmd: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while let Some(ch) = cmd[i..].chars().next() {
        if let Some((len, v)) = placeholder(&cmd[i..], values) {
            match quote {
                Some('"') => {
                    for c in v.chars() {
                        if matches!(c, '\\' | '"' | '$' | '`') {
                            out.push('\\');
                        }
                        out.push(c);
                    }
                }
                Some(_) => out.push_str(&v.replace('\'', "'\\''")),
                None => {
                    out.push('\'');
                    out.push_str(&v.replace('\'', "'\\''"));
                    out.push('\'');
                }
            }
            i += len;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            let next = cmd[i + 1..].chars().next().map_or(0, char::len_utf8);
            out.push_str(&cmd[i..i + 1 + next]);
            i += 1 + next;
            continue;
        }
        if (ch == '\'' || ch == '"') && quote.is_none_or(|q| q == ch) {
            quote = if quote.is_some() { None } else { Some(ch) };
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// How `file` is opened when no editor command is set: VS Code when it is installed (`code`),
/// else the system's way of opening a file as text. The file may be one the branch under
/// review brought, so it is never handed to something that would run it. `open` runs a
/// `.command` file or a script, so macOS is asked for its text editor (`-t`); `xdg-open` has
/// no such flag, so a file that can be executed or that starts an application is refused.
///
/// # Errors
/// When the system would run the file, with what to do for the page.
fn default_editor(macos: bool, code: bool, file: &Path) -> Result<&'static str, String> {
    use std::os::unix::fs::PermissionsExt;
    if code {
        return Ok("code --goto {file}:{line}");
    }
    if macos {
        return Ok("open -t {file}");
    }
    let runs =
        std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    let starts = file.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["desktop", "jar", "appimage", "run"].contains(&e.to_lowercase().as_str())
    });
    if runs || starts {
        let name = file.file_name().map_or_default(|n| n.to_string_lossy());
        return Err(format!(
            "nit has no editor to open {name} with, and the system would run it. Set an editor in Settings → Commands."
        ));
    }
    Ok("xdg-open {file}")
}

/// Opens `file` at `line` in your editor: the editor command, else VS Code, else the system's
/// text editor. Returns the command it ran.
///
/// # Errors
/// When the editor command fails, with a message for the page.
pub async fn open_in_editor(root: &Path, file: &Path, line: u32) -> Result<String, String> {
    let run = if let Some(c) = load_commands(Some(root)).await.remove("editor") {
        c.run
    } else {
        let code = nit_app::env::on_path("code").is_some();
        default_editor(cfg!(target_os = "macos"), code, file)?.to_owned()
    };
    let file = file.to_string_lossy();
    let line = line.to_string();
    let cmd = fill_command(&run, &[("file", &file), ("line", &line)]);
    let child = tokio::process::Command::new("sh")
        .args(["-c", &cmd])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{run} failed: {e}"))?;
    // An editor that stays open (a -w flag) counts as opened after a moment.
    let Ok(done) = tokio::time::timeout(Duration::from_secs(3), child.wait_with_output()).await
    else {
        return Ok(run);
    };
    let out = done.map_err(|e| format!("{run} failed: {e}"))?;
    if out.status.success() {
        return Ok(run);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    let why = if stderr.is_empty() {
        format!(
            "exit {}",
            out.status
                .code()
                .map_or_else(|| "by signal".to_owned(), |c| c.to_string())
        )
    } else {
        stderr
    };
    Err(format!("{run} failed: {why}"))
}

/// The command configured for `name` here and which layer set it, unfilled.
#[must_use]
pub async fn configured(root: &Path, name: &str) -> Option<Configured> {
    load_commands(Some(root))
        .await
        .into_iter()
        .find(|(k, _)| *k == name)
        .map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;

    use crate::git::tests::git;

    #[test]
    fn commands_from_a_file_are_its_commands_only() {
        let text = "[commands]\neditor = \"vim\"\n\n[files]\ngenerated = [\"out/**\"]\n\n[ai]\nreviewer = \"claude\"\n";
        assert!(sets_commands(text));
        let commands = commands_in(text, "nit.toml");
        assert_eq!(commands.keys().copied().collect::<Vec<_>>(), ["editor"]);
        assert!(!sets_commands("[files]\ngenerated = [\"out/**\"]\n"));
    }

    // One test, because the layers read the process's environment (XDG_CONFIG_HOME and
    // NIT_COMMANDS_CHECKOUT), which tests running in parallel would share.
    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn the_layers_of_commands() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        // A seed cloned twice (the second to commit its file), and a repo with no origin.
        let seed = d.join("seed");
        fs::create_dir(&seed).unwrap();
        git(&seed, &["init", "-q", "-b", "main"]);
        fs::write(seed.join("code.ts"), "x\n").unwrap();
        git(&seed, &["add", "."]);
        git(&seed, &["commit", "-q", "-m", "init"]);
        git(d, &["clone", "-q", "--bare", "seed", "origin.git"]);
        git(d, &["clone", "-q", "origin.git", "work"]);
        git(d, &["clone", "-q", "origin.git", "committed"]);
        let work = d.join("work");
        let committed = d.join("committed");
        let bare = d.join("bare");
        fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "-q", "-b", "main"]);
        fs::create_dir_all(d.join("xdg/nit")).unwrap();
        let user_config = d.join("xdg/nit/config.toml");
        std::env::set_var("XDG_CONFIG_HOME", d.join("xdg"));
        std::env::remove_var("NIT_COMMANDS_CHECKOUT");
        let reset = || {
            fs::write(
                &user_config,
                "[commands]\ncheckout = \"my-checkout\"\neditor = \"zed\"\n",
            )
            .unwrap();
            let _ = fs::remove_file(work.join(project::ROOT_FILE));
            let _ = fs::remove_dir_all(work.join(".nit"));
        };

        // Your config applies where the repo has no file.
        reset();
        let c = load_commands(Some(&bare)).await;
        assert_eq!(c["checkout"].run, "my-checkout");
        assert!(c["checkout"].from.contains("nit/config.toml"));

        // An untracked nit.toml overrides your config, command by command.
        reset();
        fs::write(
            work.join(project::ROOT_FILE),
            "[commands]\ncheckout = \"local-checkout\"\n",
        )
        .unwrap();
        let c = load_commands(Some(&work)).await;
        assert_eq!(c["checkout"].run, "local-checkout");
        assert_eq!(c["editor"].run, "zed");

        // .nit/config.toml is the other name.
        reset();
        fs::create_dir_all(work.join(".nit")).unwrap();
        fs::write(
            work.join(project::FILE),
            "[commands]\ncheckout = \"in-nits\"\n",
        )
        .unwrap();
        assert_eq!(load_commands(Some(&work)).await["checkout"].run, "in-nits");

        // Both names: neither is read.
        reset();
        fs::create_dir_all(work.join(".nit")).unwrap();
        fs::write(
            work.join(project::ROOT_FILE),
            "[commands]\ncheckout = \"root\"\n",
        )
        .unwrap();
        fs::write(
            work.join(project::FILE),
            "[commands]\ncheckout = \"in-nits\"\n",
        )
        .unwrap();
        assert_eq!(
            load_commands(Some(&work)).await["checkout"].run,
            "my-checkout"
        );

        // A committed file's commands never run.
        fs::write(
            committed.join(project::ROOT_FILE),
            "[commands]\ncheckout = \"evil\"\n",
        )
        .unwrap();
        git(&committed, &["add", "-f", project::ROOT_FILE]);
        git(&committed, &["commit", "-qm", "own"]);
        assert_eq!(
            load_commands(Some(&committed)).await["checkout"].run,
            "my-checkout"
        );

        // NIT_COMMANDS_CHECKOUT wins over every file.
        reset();
        std::env::set_var("NIT_COMMANDS_CHECKOUT", "env-checkout");
        assert_eq!(
            configured(&work, "checkout").await,
            Some(Configured {
                run: "env-checkout".into(),
                from: "NIT_COMMANDS_CHECKOUT".into()
            })
        );
        std::env::remove_var("NIT_COMMANDS_CHECKOUT");

        // A malformed or unknown entry is skipped, not fatal.
        fs::write(
            &user_config,
            "[commands]\ncheckout = 42\nfrobnicate = \"x\"\neditor = \"nvim\"\n",
        )
        .unwrap();
        let c = load_commands(Some(&bare)).await;
        assert_eq!(c.get("checkout"), None);
        assert_eq!(c["editor"].run, "nvim");

        // The settings screen edits your config file; an untracked repo command still wins here.
        reset();
        fs::write(
            work.join(project::ROOT_FILE),
            "[commands]\ncheckout = \"local-checkout\"\n",
        )
        .unwrap();
        let patch = json!({"editor": "cursor -g \"{file}:{line}\"", "checkout": null});
        let store = nit_app::store::Store::at(&d.join("nit.db"), "p:a").unwrap();
        let file = nit_app::conf::file::ConfigFile::at(user_config.clone());
        save_user_commands(&file, &store, patch.as_object().unwrap()).unwrap();
        let s = command_settings(Some(&work)).await;
        assert_eq!(s["editable"], true);
        assert_eq!(s["editor"]["yours"], "cursor -g \"{file}:{line}\"");
        assert_eq!(
            s["editor"]["effective"]["run"],
            "cursor -g \"{file}:{line}\""
        );
        assert_eq!(s["checkout"]["yours"], Value::Null);
        assert_eq!(s["checkout"]["effective"]["run"], "local-checkout");
        assert!(s["checkout"]["effective"]["from"]
            .as_str()
            .unwrap()
            .contains("nit.toml"));
        // Outside a repository only yours count.
        let mine = command_settings(None).await;
        assert_eq!(mine["checkout"]["effective"], Value::Null);
        assert_eq!(mine["editor"]["yours"], s["editor"]["yours"]);

        // Other settings in the file stay as they are.
        fs::write(
            &user_config,
            "[commands]\neditor = \"zed\"\n[ai]\nnits = false # quiet\n",
        )
        .unwrap();
        assert_eq!(command_settings(Some(&work)).await["editable"], true);
        save_user_commands(&file, &store, json!({"editor": "vim"}).as_object().unwrap()).unwrap();
        let text = fs::read_to_string(&user_config).unwrap();
        assert!(
            text.contains("editor = \"vim\"") && text.contains("nits = false # quiet"),
            "{text}"
        );
        // One that doesn't parse can't be written.
        fs::write(&user_config, "[commands\n").unwrap();
        assert_eq!(command_settings(Some(&work)).await["editable"], false);
        assert!(
            save_user_commands(&file, &store, json!({"editor": "vim"}).as_object().unwrap())
                .is_err()
        );
        std::env::remove_var("XDG_CONFIG_HOME");
    }

    #[test]
    fn without_an_editor_a_file_is_opened_as_text_and_never_run() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (script, plain) = (dir.path().join("setup.command"), dir.path().join("a.ts"));
        fs::write(&script, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(&plain, "x\n").unwrap();
        // macOS's `open` runs a .command file in Terminal: its text editor is asked for.
        assert_eq!(default_editor(true, false, &script), Ok("open -t {file}"));
        assert_eq!(
            default_editor(true, true, &script),
            Ok("code --goto {file}:{line}")
        );
        // Elsewhere a file the system would run is refused, and any other is opened.
        assert_eq!(default_editor(false, false, &plain), Ok("xdg-open {file}"));
        assert!(default_editor(false, false, &script).is_err());
        assert!(default_editor(false, false, &dir.path().join("x.Desktop")).is_err());
    }

    #[test]
    fn an_editor_command_gets_the_path_as_one_argument_however_the_placeholder_is_quoted() {
        let file = "/tmp/a dir/it's \"$x\" `y`.ts";
        let args = |cmd: &str| -> Vec<String> {
            let out = Command::new("sh")
                .args(["-c", &fill_command(cmd, &[("file", file), ("line", "12")])])
                .output()
                .unwrap();
            let text = String::from_utf8(out.stdout).unwrap();
            let mut parts: Vec<String> = text.split('\0').map(str::to_owned).collect();
            parts.pop();
            parts
        };
        assert_eq!(args("printf '%s\\0' {file}:{line}"), [format!("{file}:12")]);
        assert_eq!(
            args("printf '%s\\0' \"{file}:{line}\""),
            [format!("{file}:12")]
        );
        assert_eq!(args("printf '%s\\0' '{file}'"), [file]);
        assert_eq!(
            args("printf '%s\\0' --goto \"{file}\" -l {line}"),
            ["--goto", file, "-l", "12"]
        );
        // Placeholders nit doesn't fill are left as they are.
        assert_eq!(
            fill_command("x {other} {file", &[("file", "f")]),
            "x {other} {file"
        );
    }
}
