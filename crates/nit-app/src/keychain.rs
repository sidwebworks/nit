//! Every secret nit keeps in the OS keychain, under the service "nit".
//! `nit uninstall --purge` removes them all, so a new secret gets its name here.
//!
//! They live together in one keychain item (`secrets`, a JSON object by name), read once per
//! process: macOS asks before a program reads an item it doesn't trust yet, so one item is one
//! question where an item per secret was one each, every time nit was rebuilt or updated. Items
//! from before (one per secret) are read into it the first time and then left alone.
//!
//! On a Mac the item is kept through macOS's own `security` tool, as the GitHub CLI keeps its
//! token: macOS asks before a program it doesn't trust reads an item, and it knows nit's builds
//! only by their exact bytes, so every update asked again, and "Always Allow" lasted until the
//! next one. `security` is Apple's and stays the same. An item nit wrote itself before is read
//! once more as it was, and written again through `security` (`mac`).
//!
//! On macOS keyring's item is the one `Bun.secrets` made (a generic password in the login
//! keychain, service "nit", account the name), so secrets the Bun nit saved are found; its ACL
//! trusted the old binary, so macOS may ask once before this one reads it. On Linux Bun's items
//! carry `account` where keyring's carry `username`, so those are read and removed by hand.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use keyring::Entry;

const SERVICE: &str = "nit";

pub const ANTHROPIC: &str = "anthropic-api-key";
pub const OPENAI: &str = "openai-api-key";
/// The key for the model server nit's own engine calls at its own address, when it wants one.
pub const COMPATIBLE: &str = "compatible-api-key";

const ACCOUNT_KEY: &str = "account-api-key:";

/// The API key of the `[accounts]` entry `name`.
#[must_use]
pub fn account_key(name: &str) -> String {
    format!("{ACCOUNT_KEY}{name}")
}
/// A key older nits could save and this one never reads: only purged.
const LINEAR: &str = "linear-api-key";
/// The nit Pro key activated on this device and its activation id (`license.rs`). Not purged:
/// it is deactivated with `nit license deactivate`.
pub const LICENSE: &str = "license";

/// nit's own GitHub token, one per host.
#[must_use]
pub fn github_token_name(host: &str) -> String {
    format!("github-token:{host}")
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct KeychainError(pub String);

/// The folder that stands in for the OS keychain, one file per secret, when nit must not touch
/// yours: always in tests, and in a debug build that is kept apart from your nit, by
/// `NIT_KEYCHAIN_DIR` or by its own data folder (`NIT_DATA_DIR`, as every test daemon has; then
/// `<data>/keychain`). A release build always uses the OS keychain.
fn stand_in() -> Option<PathBuf> {
    if cfg!(any(test, feature = "testing")) {
        return Some(
            std::env::temp_dir().join(format!("nit-test-keychain-{}", std::process::id())),
        );
    }
    if !cfg!(debug_assertions) {
        return None;
    }
    crate::env::var("NIT_KEYCHAIN_DIR")
        .map(PathBuf::from)
        .or_else(|| crate::env::own_data_dir().map(|d| d.join("keychain")))
}

/// The one item every secret is in, and the mark inside it that the items from before were read.
const ALL: &str = "secrets";
const MOVED: &str = "_moved";
/// The items nit kept one by one before; a GitHub Enterprise host's token is looked for by name.
const BEFORE: [&str; 3] = [ANTHROPIC, OPENAI, LICENSE];
/// After the item couldn't be read (a prompt denied, the keychain locked), nit doesn't ask again
/// for this long: a prompt per request would be worse than waiting.
const RETRY_AFTER: Duration = Duration::from_secs(30);
const UNREADABLE: &str =
    "nit's secrets in the keychain can't be read right now; nothing was changed.";

/// What this process has read: the secrets, and the names looked for one by one and not found.
struct Seen {
    secrets: Option<BTreeMap<String, String>>,
    missing: BTreeSet<String>,
    /// When the item last couldn't be read.
    failed_at: Option<Instant>,
    /// An item from before couldn't be read: the others are used, but nothing is marked moved,
    /// so the next start reads them again.
    incomplete: bool,
}
static SEEN: Mutex<Seen> = Mutex::new(Seen {
    secrets: None,
    missing: BTreeSet::new(),
    failed_at: None,
    incomplete: false,
});

fn seen() -> std::sync::MutexGuard<'static, Seen> {
    crate::sync::lock(&SEEN)
}

/// How long a request in the server waits for the first read: a keychain that answers does so
/// in milliseconds, and one that is asking the person a question may never.
const PATIENCE: Duration = Duration::from_millis(800);
const WAITING: &str =
    "The system is asking whether nit may read its keychain. Answer it and nit goes on.";
/// When the server's read began on its own thread, while it runs.
static READING: Mutex<Option<Instant>> = Mutex::new(None);

fn in_server() -> bool {
    tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
}

/// The server's read of the keychain has waited longer than a read takes: a system prompt is
/// open, or the keychain is locked. The page says so, and asks again.
#[must_use]
pub fn waiting() -> bool {
    crate::sync::lock(&READING).is_some_and(|at| at.elapsed() >= PATIENCE)
}

/// What this process has read, to read a secret from or change. In the server the keychain is
/// first read on a thread of its own, and a request waits [`PATIENCE`] for it at most: macOS
/// asks before a build it hasn't seen reads the item, and every request that needed a secret
/// (the licence, so every review) waited behind that question for as long as it stayed open.
/// The CLI waits: the person who would answer is the one who ran it.
///
/// # Errors
/// When the read is still waiting on the system.
fn locked() -> Result<std::sync::MutexGuard<'static, Seen>, KeychainError> {
    if !in_server() {
        return Ok(seen());
    }
    loop {
        match SEEN.try_lock() {
            Err(std::sync::TryLockError::WouldBlock) => {}
            Err(std::sync::TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
            Ok(held) => {
                let failed = held.failed_at.is_some_and(|at| at.elapsed() < RETRY_AFTER);
                if held.secrets.is_some() || failed {
                    return Ok(held);
                }
                drop(held);
                let mut reading = crate::sync::lock(&READING);
                if reading.is_none() {
                    *reading = Some(Instant::now());
                    std::thread::spawn(|| {
                        let _ = load(&mut seen());
                        *crate::sync::lock(&READING) = None;
                    });
                }
            }
        }
        let began = *crate::sync::lock(&READING);
        if began.is_some_and(|at| at.elapsed() >= PATIENCE) {
            return Err(KeychainError(WAITING.into()));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Runs a keychain call, which can wait on a system prompt, without holding up the server's
/// other requests: inside nit's runtime the worker's other tasks move to another thread.
fn blocking<T>(call: impl FnOnce() -> T) -> T {
    if in_server() {
        tokio::task::block_in_place(call)
    } else {
        call()
    }
}

/// The item's secrets. An item that is there but isn't nit's JSON is an error, never "empty":
/// treating it as empty would let the next save write over it.
fn parse(item: Option<String>) -> Result<BTreeMap<String, String>, KeychainError> {
    match item {
        None => Ok(BTreeMap::new()),
        Some(text) => serde_json::from_str(&text).map_err(|_| KeychainError(UNREADABLE.into())),
    }
}

fn write(secrets: &BTreeMap<String, String>) -> Result<(), KeychainError> {
    let text = serde_json::to_string(secrets).map_err(|e| KeychainError(e.to_string()))?;
    item_set(ALL, Some(&ascii(&text)))
}

/// JSON with every character past ASCII written as an escape: the item then holds printable
/// ASCII only, which `security` gives back as it was (anything else it gives as hex).
fn ascii(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

/// Reads the item and, without the mark, the items from before. `incomplete` when one of those
/// couldn't be read.
fn read_all() -> Result<(BTreeMap<String, String>, bool), KeychainError> {
    let mut secrets = parse(item_get(ALL)?)?;
    let mut incomplete = false;
    if !secrets.contains_key(MOVED) {
        let github = github_token_name("github.com");
        let mut found = false;
        for name in BEFORE.into_iter().chain([github.as_str()]) {
            match item_get(name) {
                Ok(Some(value)) if !value.is_empty() => {
                    secrets.entry(name.to_owned()).or_insert(value);
                    found = true;
                }
                Ok(_) => {}
                Err(_) => incomplete = true,
            }
        }
        // Nothing from before and nothing saved yet: no item is made just to hold the mark.
        if found && !incomplete {
            secrets.insert(MOVED.to_owned(), "1".to_owned());
            // One that can't be saved is read again next time; nothing is lost.
            let _ = write(&secrets);
        }
    }
    Ok((secrets, incomplete))
}

/// The secrets, read once. A read that fails is an error, and is tried again after a while.
fn load(seen: &mut Seen) -> Result<&mut BTreeMap<String, String>, KeychainError> {
    let secrets = if let Some(secrets) = seen.secrets.take() {
        secrets
    } else {
        if seen.failed_at.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return Err(KeychainError(UNREADABLE.into()));
        }
        match read_all() {
            Ok((secrets, incomplete)) => {
                seen.failed_at = None;
                seen.incomplete = incomplete;
                secrets
            }
            Err(e) => {
                seen.failed_at = Some(Instant::now());
                return Err(e);
            }
        }
    };
    Ok(seen.secrets.insert(secrets))
}

/// The secret, or `None` when there is none or the keychain cannot be read.
#[must_use]
pub fn get(name: &str) -> Option<String> {
    read(name).ok().flatten()
}

/// The secret, `None` when there is none.
///
/// # Errors
/// When the keychain can't be read (a prompt denied, the keychain locked).
pub fn read(name: &str) -> Result<Option<String>, KeychainError> {
    blocking(|| {
        let mut seen = locked()?;
        if let Some(value) = load(&mut seen)?.get(name) {
            return Ok(Some(value.clone()));
        }
        // A name nit doesn't list (another GitHub host's token) may still be an item of its own.
        if BEFORE.contains(&name) || name == MOVED || seen.missing.contains(name) {
            return Ok(None);
        }
        let Ok(Some(value)) = item_get(name).map(|v| v.filter(|v| !v.is_empty())) else {
            seen.missing.insert(name.to_owned());
            return Ok(None);
        };
        let secrets = load(&mut seen)?;
        secrets.insert(name.to_owned(), value.clone());
        let _ = write(secrets);
        Ok(Some(value))
    })
}

/// Forgets what this process read: the next `get` reads the keychain again. For a secret
/// another nit saved since (the CLI beside the server).
pub fn forget() {
    // A read under way holds them, and what it reads is the newest there is.
    let Ok(mut seen) = SEEN.try_lock() else {
        return;
    };
    seen.secrets = None;
    seen.missing.clear();
    seen.failed_at = None;
}

/// Saves a secret, or removes it with `None` or an empty string.
///
/// # Errors
/// When the keychain refuses, or its secrets can't be read: nothing is written then, so a read
/// that failed never costs the secrets already there.
pub fn set(name: &str, value: Option<&str>) -> Result<(), KeychainError> {
    blocking(|| {
        let mut seen = locked()?;
        let mine = load(&mut seen)?.clone();
        // Another nit (the CLI beside the daemon) may have saved since this one read: start from
        // what the keychain holds now, so its secret isn't written over. An item no nit has
        // marked yet holds nothing newer than what this one read.
        let now = parse(item_get(ALL)?)?;
        let mut secrets = if now.contains_key(MOVED) { now } else { mine };
        if !seen.incomplete {
            secrets.insert(MOVED.to_owned(), "1".to_owned());
        }
        let value = value.filter(|v| !v.is_empty());
        match value {
            Some(v) => secrets.insert(name.to_owned(), v.to_owned()),
            None => secrets.remove(name),
        };
        // The mark stays with the item even when no secret is left, so the items from before
        // are never read back in after a secret was removed.
        write(&secrets)?;
        if value.is_none() {
            // The item from before, if nit once kept this secret on its own.
            let _ = item_set(name, None);
        }
        seen.missing.remove(name);
        seen.secrets = Some(secrets);
        Ok(())
    })
}

/// In tests, how long the next reads of the item wait, as on a system prompt.
#[cfg(test)]
static SLOW: Mutex<Duration> = Mutex::new(Duration::ZERO);

fn item_get(name: &str) -> Result<Option<String>, KeychainError> {
    #[cfg(test)]
    std::thread::sleep(*crate::sync::lock(&SLOW));
    match stand_in() {
        Some(dir) => match std::fs::read_to_string(dir.join(name)) {
            Ok(value) => Ok(Some(value)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(KeychainError(e.to_string())),
        },
        None => os_get(name),
    }
}

fn item_set(name: &str, value: Option<&str>) -> Result<(), KeychainError> {
    let Some(dir) = stand_in() else {
        return os_set(name, value);
    };
    let file = dir.join(name);
    match value.filter(|v| !v.is_empty()) {
        Some(v) => std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, v)),
        None => match std::fs::remove_file(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        },
    }
    .map_err(|e| KeychainError(e.to_string()))
}

/// The item, `None` when there is none, and an error when it is there but can't be read (a
/// prompt denied, the keychain locked): the two are never confused.
#[cfg(target_os = "macos")]
fn os_get(name: &str) -> Result<Option<String>, KeychainError> {
    mac::get(name)
}

#[cfg(not(target_os = "macos"))]
fn os_get(name: &str) -> Result<Option<String>, KeychainError> {
    keyring_get(name)
}

fn keyring_get(name: &str) -> Result<Option<String>, KeychainError> {
    let entry = Entry::new(SERVICE, name).map_err(|e| KeychainError(e.to_string()))?;
    let own = match entry.get_password() {
        Ok(value) => Some(value),
        Err(keyring::Error::NoEntry) => None,
        Err(e) => return Err(KeychainError(e.to_string())),
    };
    #[cfg(target_os = "linux")]
    let own = own.or_else(|| bun::get(name));
    Ok(own)
}

#[cfg(target_os = "macos")]
fn os_set(name: &str, value: Option<&str>) -> Result<(), KeychainError> {
    mac::set(name, value)
}

#[cfg(not(target_os = "macos"))]
fn os_set(name: &str, value: Option<&str>) -> Result<(), KeychainError> {
    keyring_set(name, value)
}

fn keyring_set(name: &str, value: Option<&str>) -> Result<(), KeychainError> {
    let entry = Entry::new(SERVICE, name).map_err(|e| KeychainError(e.to_string()))?;
    // Bun's copy would outlive a removal or shadow nothing after a save; either way it goes.
    #[cfg(target_os = "linux")]
    bun::delete(name);
    match value.filter(|v| !v.is_empty()) {
        Some(v) => entry.set_password(v),
        None => match entry.delete_credential() {
            Err(keyring::Error::NoEntry) => Ok(()),
            r => r,
        },
    }
    .map_err(|e| KeychainError(e.to_string()))
}

/// Removes every secret nit saved (`nit uninstall --purge`).
/// Only github.com's token; nit keeps no list of the Enterprise hosts it saved tokens for.
pub fn purge() {
    let accounts: Vec<String> = blocking(|| {
        let mut seen = locked()?;
        let names = load(&mut seen)?.keys();
        Ok::<_, KeychainError>(
            names
                .filter(|n| n.starts_with(ACCOUNT_KEY))
                .cloned()
                .collect(),
        )
    })
    .unwrap_or_default();
    let github = github_token_name("github.com");
    let known = [ANTHROPIC, OPENAI, COMPATIBLE, LINEAR, &github];
    for name in known.into_iter().chain(accounts.iter().map(String::as_str)) {
        // One that will not go is no reason to keep the others.
        let _ = set(name, None);
    }
}

/// The login keychain through `/usr/bin/security`.
#[cfg(target_os = "macos")]
mod mac {
    use std::io::Write as _;
    use std::process::{Command, Output, Stdio};

    use super::{keyring_get, keyring_set, KeychainError, SERVICE};

    const SECURITY: &str = "/usr/bin/security";
    /// The item's comment, which says it was written through `security` and can be read through
    /// it without a question. Attributes are read without one, the secret is not.
    const MARK: &str = "nit: kept through security";
    /// `security`'s answer when there is no such item.
    const MISSING: i32 = 44;
    /// The longest command `security -i` reads whole; it cuts a longer one short.
    const LONGEST: usize = 4000;

    fn run(args: &[&str]) -> Result<Output, KeychainError> {
        Command::new(SECURITY)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| KeychainError(format!("security didn't run: {e}")))
    }

    fn said(out: &Output) -> KeychainError {
        KeychainError(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }

    /// The item's attributes, `None` when there is none.
    fn attributes(name: &str) -> Result<Option<String>, KeychainError> {
        let out = run(&["find-generic-password", "-s", SERVICE, "-a", name])?;
        match out.status.code() {
            Some(0) => Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned())),
            Some(MISSING) => Ok(None),
            _ => Err(said(&out)),
        }
    }

    fn ours(attributes: &str) -> bool {
        attributes.contains(&format!("\"icmt\"<blob>=\"{MARK}\""))
    }

    pub fn get(name: &str) -> Result<Option<String>, KeychainError> {
        match attributes(name)? {
            None => Ok(None),
            Some(a) if ours(&a) => {
                let out = run(&["find-generic-password", "-s", SERVICE, "-a", name, "-w"])?;
                if !out.status.success() {
                    return Err(said(&out));
                }
                let text = String::from_utf8_lossy(&out.stdout);
                Ok(Some(text.strip_suffix('\n').unwrap_or(&text).to_owned()))
            }
            // Written by a nit before this one: read as it was (macOS may ask this once), and
            // written again through `security` so it never asks again. One that can't be (not
            // plain text) stays as it is.
            Some(_) => {
                let value = keyring_get(name)?;
                if let Some(value) = &value {
                    let _ = set(name, Some(value));
                }
                Ok(value)
            }
        }
    }

    pub fn set(name: &str, value: Option<&str>) -> Result<(), KeychainError> {
        let before = attributes(name)?;
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            return match before {
                None => Ok(()),
                Some(a) if ours(&a) => {
                    let out = run(&["delete-generic-password", "-s", SERVICE, "-a", name])?;
                    if out.status.success() || out.status.code() == Some(MISSING) {
                        Ok(())
                    } else {
                        Err(said(&out))
                    }
                }
                Some(_) => keyring_set(name, None),
            };
        };
        let command = add(name, value)?;
        // One written by a nit before trusts that build alone: it goes, and is made again.
        if before.as_deref().is_some_and(|a| !ours(a)) {
            keyring_set(name, None)?;
        }
        let mut child = Command::new(SECURITY)
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| KeychainError(format!("security didn't run: {e}")))?;
        // On its input, not in its arguments, where any program could read the secret.
        if let Some(mut input) = child.stdin.take() {
            input
                .write_all(command.as_bytes())
                .map_err(|e| KeychainError(e.to_string()))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| KeychainError(e.to_string()))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(said(&out))
        }
    }

    /// The line `security -i` reads to save `value`, which is printable ASCII.
    fn add(name: &str, value: &str) -> Result<String, KeychainError> {
        if !value.bytes().all(|b| (0x20..0x7f).contains(&b)) {
            return Err(KeychainError(
                "nit keeps only plain text in the keychain".into(),
            ));
        }
        let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        let line = format!(
            "add-generic-password -U -s {} -a {} -j {} -w {}\n",
            quote(SERVICE),
            quote(name),
            quote(MARK),
            quote(value)
        );
        if line.len() > LONGEST {
            return Err(KeychainError(
                "nit's secrets are too long to keep in the keychain".into(),
            ));
        }
        Ok(line)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_secret_is_quoted_for_securitys_input_and_one_too_long_is_refused() {
            assert_eq!(
                add("secrets", r#"{"a":"b\\c"}"#).unwrap(),
                format!(
                    "add-generic-password -U -s \"nit\" -a \"secrets\" -j \"{MARK}\" -w \"{{\\\"a\\\":\\\"b\\\\\\\\c\\\"}}\"\n"
                )
            );
            assert!(add("secrets", "é").is_err());
            assert!(add("secrets", &"a".repeat(LONGEST)).is_err());
            assert!(ours(&format!("    \"icmt\"<blob>=\"{MARK}\"\n")));
            assert!(!ours("    \"icmt\"<blob>=<NULL>\n"));
        }
    }
}

/// The items `Bun.secrets` saved through libsecret: attributes `service` and `account`.
#[cfg(target_os = "linux")]
mod bun {
    use std::collections::HashMap;

    use dbus_secret_service::{EncryptionType, Item, SecretService};

    fn items<T>(name: &str, f: impl Fn(&Item<'_>) -> Option<T>) -> Option<T> {
        let ss = SecretService::connect(EncryptionType::Dh).ok()?;
        let found = ss
            .search_items(HashMap::from([
                ("service", super::SERVICE),
                ("account", name),
            ]))
            .ok()?;
        found
            .unlocked
            .iter()
            .chain(&found.locked)
            .filter_map(|i| {
                i.ensure_unlocked().ok()?;
                f(i)
            })
            .last()
    }

    pub fn get(name: &str) -> Option<String> {
        items(name, |i| String::from_utf8(i.get_secret().ok()?).ok())
    }

    pub fn delete(name: &str) {
        let _ = items(name, |i| i.delete().ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_is_plain_ascii_json_that_reads_back_the_same() {
        let secrets = BTreeMap::from([("k".to_owned(), "é – 😀 \"q\"".to_owned())]);
        let text = ascii(&serde_json::to_string(&secrets).unwrap());
        assert!(text.bytes().all(|b| (0x20..0x7f).contains(&b)));
        assert_eq!(parse(Some(text)).unwrap(), secrets);
    }

    // Touches the real keychain with a throwaway name: `cargo test -p nit-app -- --ignored keychain`.
    /// A secret the Bun nit saved (`Bun.secrets`) is found. Save one first:
    /// `bun -e 'await Bun.secrets.set({service: "nit", name: "nit-compat-test", value: "from-bun"})'`.
    #[test]
    #[ignore = "uses the OS keychain and a secret Bun saved"]
    fn finds_a_secret_bun_saved() {
        assert_eq!(
            os_get("nit-compat-test").unwrap().as_deref(),
            Some("from-bun")
        );
        os_set("nit-compat-test", None).unwrap();
        assert_eq!(os_get("nit-compat-test").unwrap(), None);
    }

    #[test]
    #[ignore = "uses the OS keychain"]
    fn saves_reads_and_removes_a_secret() {
        let name = "nit-port-test";
        os_set(name, Some("s3cret")).unwrap();
        assert_eq!(os_get(name).unwrap().as_deref(), Some("s3cret"));
        os_set(name, Some("again")).unwrap();
        assert_eq!(os_get(name).unwrap().as_deref(), Some("again"));
        os_set(name, Some("")).unwrap();
        assert_eq!(os_get(name).unwrap(), None);
        // Removing what is not there is fine.
        os_set(name, None).unwrap();
    }

    /// An item a nit wrote itself before is read as it was, and the next save writes it again
    /// through `security`, which then reads it without a question.
    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "uses the OS keychain"]
    fn an_item_from_before_is_read_then_kept_through_security() {
        let name = "nit-port-test-before";
        let kept = |name: &str| {
            let out = std::process::Command::new("/usr/bin/security")
                .args(["find-generic-password", "-s", SERVICE, "-a", name, "-w"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        keyring_set(name, Some("old")).unwrap();
        assert_eq!(os_get(name).unwrap().as_deref(), Some("old"));
        // Read once, it is kept through `security` from then on.
        assert_eq!(kept(name), "old\n");
        os_set(name, Some(r#"{"k":"new \"q\""}"#)).unwrap();
        assert_eq!(kept(name), "{\"k\":\"new \\\"q\\\"\"}\n");
        assert_eq!(
            os_get(name).unwrap().as_deref(),
            Some(r#"{"k":"new \"q\""}"#)
        );
        os_set(name, None).unwrap();
        assert_eq!(os_get(name).unwrap(), None);
    }

    /// Forgets what this process read, as a new process would.
    fn forget() {
        let mut seen = seen();
        seen.secrets = None;
        seen.missing.clear();
        seen.failed_at = None;
        seen.incomplete = false;
    }

    /// One test, since the secrets read are the process's: tests never reach the OS keychain,
    /// every secret is in the one item, an item from before is found and joins it, another
    /// nit's save is kept, a removed secret stays removed, and an item that can't be read is
    /// never written over.
    #[test]
    fn secrets_share_one_item_that_is_never_written_over_unread() {
        let dir = stand_in().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let item = || parse(std::fs::read_to_string(dir.join(ALL)).ok()).unwrap();
        // Kept on their own by an older nit: one nit lists, one under a name it doesn't.
        std::fs::write(dir.join(ANTHROPIC), "old-key").unwrap();
        std::fs::write(dir.join("github-token:ghe.example"), "old-token").unwrap();
        forget();
        assert_eq!(get(ANTHROPIC).as_deref(), Some("old-key"));
        assert_eq!(item().get(MOVED).map(String::as_str), Some("1"));
        set("nit-guard-test", Some("x")).unwrap();
        assert_eq!(item().get("nit-guard-test").map(String::as_str), Some("x"));
        assert!(!dir.join("nit-guard-test").exists());
        assert_eq!(
            get("github-token:ghe.example").as_deref(),
            Some("old-token")
        );
        assert_eq!(get("nit-never-saved"), None);
        // Another nit saves between this one's read and its next save.
        let mut theirs = item();
        theirs.insert("nit-other-process".into(), "kept".into());
        std::fs::write(dir.join(ALL), serde_json::to_string(&theirs).unwrap()).unwrap();
        set("nit-guard-test", None).unwrap();
        assert_eq!(get("nit-guard-test"), None);
        assert_eq!(get("nit-other-process").as_deref(), Some("kept"));

        // Every secret removed: the item stays with its mark, the item from before goes, and a
        // new process doesn't bring the removed key back.
        for name in [ANTHROPIC, "nit-other-process", "github-token:ghe.example"] {
            set(name, None).unwrap();
        }
        assert_eq!(item().keys().collect::<Vec<_>>(), [MOVED]);
        assert!(!dir.join(ANTHROPIC).exists());
        std::fs::write(dir.join(ANTHROPIC), "left-behind").unwrap();
        forget();
        assert_eq!(get(ANTHROPIC), None);

        // A key only an older nit read is purged with the rest.
        std::fs::write(
            dir.join(ALL),
            r#"{"_moved":"1","linear-api-key":"a","openai-api-key":"b"}"#,
        )
        .unwrap();
        forget();
        purge();
        assert_eq!(item().keys().collect::<Vec<_>>(), [MOVED]);

        // The item can't be read as nit's: nothing is read from it, and nothing is written over it.
        std::fs::write(dir.join(ALL), "not json").unwrap();
        forget();
        assert_eq!(get(ANTHROPIC), None);
        assert!(set(OPENAI, Some("new")).is_err());
        assert_eq!(std::fs::read_to_string(dir.join(ALL)).unwrap(), "not json");
        // Readable again later (after the wait): it is used as it is.
        std::fs::write(dir.join(ALL), r#"{"_moved":"1","openai-api-key":"theirs"}"#).unwrap();
        forget();
        assert_eq!(get(OPENAI).as_deref(), Some("theirs"));

        // In the server a read that waits (a system prompt) holds no request: each is told so
        // within a second, at once after the first, and the secret is there when the read ends.
        forget();
        *crate::sync::lock(&SLOW) = Duration::from_secs(3);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let ask = || tokio::spawn(async { (Instant::now(), read(OPENAI)) });
            let (began, first) = ask().await.unwrap();
            assert_eq!(first.unwrap_err().0, WAITING);
            assert!(began.elapsed() < Duration::from_secs(2));
            assert!(waiting());
            let (began, second) = ask().await.unwrap();
            assert!(second.is_err() && began.elapsed() < Duration::from_millis(200));
            *crate::sync::lock(&SLOW) = Duration::ZERO;
            tokio::time::sleep(Duration::from_secs(4)).await;
            assert!(!waiting());
            let (began, third) = ask().await.unwrap();
            assert_eq!(third.unwrap().as_deref(), Some("theirs"));
            assert!(began.elapsed() < Duration::from_millis(200));
        });
    }
}
