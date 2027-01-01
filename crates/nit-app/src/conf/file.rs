//! config.toml itself: reading it into a `Config` with its problems, watching it, and writing a
//! key while keeping your comments and order.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use serde_json::{json, Value};

use super::schema::{accept, dotted, get_at, remove_at, schema, set_at, undotted};
use super::settings::{AccountAgent, Config};
use crate::store::Store;
use crate::sync::lock;
use crate::term;

/// `~/.config/nit/config.toml`, or under `XDG_CONFIG_HOME`.
#[must_use]
pub fn user_config_path() -> PathBuf {
    crate::env::config_home().join("nit").join("config.toml")
}

// ---------- reading

/// Something wrong in the file: where, and what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "ConfigProblem")
)]
pub struct Problem {
    /// The key, dotted; empty for the file as a whole.
    pub key: String,
    pub line: Option<usize>,
    pub message: String,
}

/// The file as nit last read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loaded {
    pub config: Config,
    pub problems: Vec<Problem>,
    /// The keys written in the file, dotted, good or bad.
    pub present: BTreeSet<String>,
    /// The file didn't parse, so nit can't write it.
    pub broken: bool,
}

#[must_use]
pub fn line_of(text: &str, at: usize) -> usize {
    text[..at.min(text.len())].matches('\n').count() + 1
}

/// Writes a settings file whole, through a temporary one of this write's own, so a reader never
/// sees half of it and a crash leaves the old one. Its folder is made when it isn't there.
///
/// # Errors
/// When it can't be written: the file is then as it was.
pub fn write_whole(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = file.with_extension(format!("toml.{}.{n}.tmp", std::process::id()));
    let written = std::fs::File::create(&tmp)
        .and_then(|mut out| {
            out.write_all(text.as_bytes())?;
            out.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// The line the key `path` is on in `text`, when it is TOML and has it.
#[must_use]
pub fn line_of_key(text: &str, path: &[&str]) -> Option<usize> {
    let doc = toml_edit::Document::parse(text).ok()?;
    let path: Vec<String> = path.iter().map(|p| (*p).to_owned()).collect();
    key_line(&doc, text, &path)
}

/// The line `path`'s key is on.
fn key_line(doc: &toml_edit::Document<&str>, text: &str, path: &[String]) -> Option<usize> {
    let mut table: &dyn toml_edit::TableLike = doc.as_table();
    let (last, parents) = path.split_last()?;
    for seg in parents {
        table = table.get(seg)?.as_table_like()?;
    }
    let span = table.key(last)?.span()?;
    Some(line_of(text, span.start))
}

/// Every value written in `file`, with its path; unknown keys separately.
fn leaves(
    node: &Value,
    file: &Value,
    path: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, Value)>,
    unknown: &mut Vec<Vec<String>>,
) {
    let Some(map) = file.as_object() else { return };
    for (k, v) in map {
        path.push(k.clone());
        let sub = node
            .get("properties")
            .and_then(|p| p.get(k))
            .or_else(|| node.get("additionalProperties").filter(|a| a.is_object()));
        match sub {
            Some(sub) if sub.get("properties").is_some() && v.is_object() => {
                leaves(sub, v, path, out, unknown);
            }
            Some(sub)
                if sub
                    .get("additionalProperties")
                    .is_some_and(Value::is_object)
                    && sub.get("type") == Some(&json!("object"))
                    && v.is_object() =>
            {
                leaves(sub, v, path, out, unknown);
            }
            Some(_) => out.push((path.clone(), v.clone())),
            None => unknown.push(path.clone()),
        }
        path.pop();
    }
}

/// Reads config.toml's text. A key that's wrong keeps its `last` value and is reported; the rest
/// apply. A file that doesn't parse changes nothing.
#[must_use]
pub fn read(text: &str, last: &Loaded) -> Loaded {
    let doc = match toml_edit::Document::parse(text) {
        Ok(doc) => doc,
        Err(e) => {
            return Loaded {
                problems: vec![Problem {
                    key: String::new(),
                    line: e.span().map(|s| line_of(text, s.start)),
                    message: e.message().to_owned(),
                }],
                broken: true,
                ..last.clone()
            }
        }
    };
    let file: Value = toml::from_str(text).unwrap_or_else(|_| json!({}));
    let (mut found, mut unknown) = (Vec::new(), Vec::new());
    leaves(schema(), &file, &mut Vec::new(), &mut found, &mut unknown);
    let last_json = serde_json::to_value(&last.config).unwrap_or_default();
    let mut config = serde_json::to_value(Config::default()).unwrap_or_default();
    let problem = |path: &[String], message| Problem {
        key: dotted(path),
        line: key_line(&doc, text, path),
        message,
    };
    let mut problems = Vec::new();
    let mut present = BTreeSet::new();
    for (path, value) in &found {
        present.insert(dotted(path));
        match accept(&config, path, value) {
            Ok(next) => config = next,
            Err(message) => {
                match get_at(&last_json, path) {
                    Some(old) => set_at(&mut config, path, old.clone()),
                    None => remove_at(&mut config, path),
                }
                problems.push(problem(path, message));
            }
        }
    }
    for path in unknown {
        problems.push(problem(&path, "nit has no such setting".into()));
    }
    let config: Config = serde_json::from_value(config).unwrap_or_else(|_| last.config.clone());
    let mut wrong = wrong_servers(&config);
    wrong.extend(wrong_accounts(&config));
    problems.extend(
        wrong
            .into_iter()
            .map(|(path, message)| problem(&path, message)),
    );
    Loaded {
        config,
        problems,
        present,
        broken: false,
    }
}

/// An `ai.account` or a `[repo."…".ai] account` that names no `[accounts]` entry, so AI is off there; and a Codex
/// account's `signed-in-as`, which Codex gives nit nothing to check against.
fn wrong_accounts(config: &Config) -> Vec<(Vec<String>, String)> {
    let mut wrong = Vec::new();
    let everywhere = Some((vec!["ai".to_owned()], config.ai.account.as_str()));
    let scoped = config.repo.iter().filter_map(|(repo, settings)| {
        let name = settings.ai.account.as_deref()?;
        Some((vec!["repo".to_owned(), repo.clone(), "ai".to_owned()], name))
    });
    for (mut path, name) in everywhere
        .filter(|(_, name)| !name.is_empty())
        .into_iter()
        .chain(scoped)
    {
        if !config.accounts.contains_key(name) {
            let names: Vec<&str> = config.accounts.keys().map(String::as_str).collect();
            path.push("account".into());
            wrong.push((
                path,
                format!("no account \"{name}\" (known: {})", names.join(", ")),
            ));
        }
    }
    for (repo, settings) in &config.repo {
        let ai = &settings.ai;
        let beside = [
            (ai.reviewer.is_some(), vec!["reviewer"]),
            (
                ai.claude.as_ref().is_some_and(|c| c.sign_in.is_some()),
                vec!["claude", "sign-in"],
            ),
            (
                ai.codex.as_ref().is_some_and(|c| c.sign_in.is_some()),
                vec!["codex", "sign-in"],
            ),
        ];
        for (_, key) in beside
            .iter()
            .filter(|(set, _)| *set && ai.account.is_some())
        {
            let mut path = vec!["repo".to_owned(), repo.clone(), "ai".to_owned()];
            path.extend(key.iter().map(|k| (*k).to_owned()));
            wrong.push((
                path,
                "the account beside it already says the agent and how it signs in: remove this"
                    .into(),
            ));
        }
    }
    for (name, account) in &config.accounts {
        if account.agent == AccountAgent::Codex && account.signed_in_as.is_some() {
            wrong.push((
                vec!["accounts".into(), name.clone(), "signed-in-as".into()],
                "Codex doesn't say who is signed in, so nit can't check this: remove it".into(),
            ));
        }
    }
    wrong
}

/// What is wrong with the language servers, by key, where each key alone is right.
fn wrong_servers(config: &Config) -> Vec<(Vec<String>, String)> {
    let mut wrong = Vec::new();
    for (id, server) in &config.language_servers {
        if let Err(message) = server.declared(id) {
            wrong.push((vec!["language-servers".into(), id.clone()], message));
        }
    }
    // An id nit doesn't know turns nothing on, and the others stay on. It stays in the list, so
    // Settings writing the list again doesn't lose it before you fix its server.
    let yours = config.declared_servers();
    let known: Vec<&str> = nit_lsp::adapters()
        .iter()
        .map(|a| a.id)
        .chain(yours.iter().map(nit_lsp::Declared::id))
        .collect();
    let adapters = nit_lsp::adapters();
    let yours_serving = |language: &nit_lsp::Adapter, id: &str| {
        config.language_servers.get(id).is_some_and(|s| {
            language
                .languages
                .iter()
                .any(|(ext, _)| s.extensions.contains_key(*ext))
        })
    };
    for (id, chosen) in &config.languages {
        let at = |key: &str| vec!["languages".into(), id.clone(), key.into()];
        let Some(language) = adapters.iter().find(|a| a.id == id) else {
            let ids: Vec<&str> = adapters.iter().map(|a| a.id).collect();
            wrong.push((
                vec!["languages".into(), id.clone()],
                format!("no language \"{id}\" (known: {})", ids.join(", ")),
            ));
            continue;
        };
        let server = chosen.server.as_str();
        let theirs = language.candidates.iter().any(|c| c.id == server);
        if !server.is_empty() && !theirs && !yours_serving(language, server) {
            let names: Vec<&str> = language.candidates.iter().map(|c| c.id).collect();
            wrong.push((
                at("server"),
                format!(
                    "no server \"{server}\" for {}: nit's ({}) or one of your [language-servers] that serves its files",
                    language.name,
                    names.join(", ")
                ),
            ));
        }
        for linter in chosen
            .linters
            .iter()
            .filter(|l| !yours_serving(language, l))
        {
            wrong.push((
                at("linters"),
                format!(
                    "\"{linter}\" isn't one of your [language-servers] that serves {} files",
                    language.name
                ),
            ));
        }
    }
    for (repo, settings) in &config.repo {
        let lists = [
            ("language-servers", &settings.language_servers),
            ("language-servers-off", &settings.language_servers_off),
        ];
        for (key, ids) in lists {
            for id in ids.iter().filter(|id| !known.contains(&id.as_str())) {
                wrong.push((
                    vec!["repo".into(), repo.clone(), key.into()],
                    format!("no language server \"{id}\" (known: {})", known.join(", ")),
                ));
            }
        }
        // An override key written as a folder must be a folder: a typo'd `~/work` would match
        // nothing and the reviewer would silently stay the default.
        if should_be_a_folder(repo) && !expanded_repo(repo).is_dir() {
            wrong.push((
                vec!["repo".into(), repo.clone()],
                format!("\"{repo}\" isn't a folder, so it matches no repository"),
            ));
        }
    }
    wrong
}

/// Whether a `[repo."…"]` key reads as a folder to match repositories under.
fn should_be_a_folder(key: &str) -> bool {
    key == "~" || key.starts_with("~/") || key.starts_with('/')
}

/// A folder key with `~` as the home directory.
fn expanded_repo(key: &str) -> PathBuf {
    if key == "~" {
        crate::store::home()
    } else if let Some(rest) = key.strip_prefix("~/") {
        crate::store::home().join(rest)
    } else {
        PathBuf::from(key)
    }
}

// ---------- the file

/// config.toml and what nit last read from it. Re-read when its size or time changes.
pub struct ConfigFile {
    path: PathBuf,
    /// The size and time last read (`None` before the first read; `Some(None)` for no file).
    state: Mutex<(Option<Stamp>, Arc<Loaded>)>,
    writing: Mutex<()>,
    /// Counts the reads that changed something, so every watcher sees each change.
    generation: std::sync::atomic::AtomicU64,
}

type Stamp = Option<(std::time::SystemTime, u64)>;

/// The header nit writes into a config.toml it creates; the first line points editors that read
/// TOML (Taplo, Even Better TOML) at the schema beside it.
const HEADER: &str = "#:schema ./config.schema.json\n# nit's settings. Settings (⌘,) writes here too; your comments and order are kept.\n";

/// The keys nit wrote itself, kept in the store, so putting one back to its default removes it.
const WRITTEN: &str = "config.written";

impl ConfigFile {
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        let file = Self {
            path,
            state: Mutex::new((None, Arc::new(Loaded::default()))),
            writing: Mutex::new(()),
            generation: std::sync::atomic::AtomicU64::new(0),
        };
        file.refresh();
        file
    }

    /// The user's config.toml.
    pub fn shared() -> &'static Self {
        static FILE: OnceLock<ConfigFile> = OnceLock::new();
        FILE.get_or_init(|| {
            // Tests never read or write your config.toml.
            if cfg!(any(test, feature = "testing")) {
                let dir = std::env::temp_dir().join(format!("nit-test-{}", std::process::id()));
                return Self::at(dir.join("config.toml"));
            }
            Self::at(user_config_path())
        })
    }

    /// Goes up each time a read changes the settings.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The settings now (a look at the file's size and time first).
    /// A write under way is waited for: a page loaded right after a save reads what it saved.
    pub fn get(&self) -> Arc<Loaded> {
        let _written = lock(&self.writing);
        self.loaded()
    }

    fn loaded(&self) -> Arc<Loaded> {
        self.refresh();
        Arc::clone(&lock(&self.state).1)
    }

    /// The file's text; empty when there is none. One that is there but can't be read (not
    /// UTF-8, not allowed) is an error, never empty: a save would write over it.
    fn text(&self) -> std::io::Result<String> {
        match std::fs::read_to_string(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            r => r,
        }
    }

    fn stamp(&self) -> Stamp {
        let meta = std::fs::metadata(&self.path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// Reads the file again if it changed; whether it did. Problems new since the last read are
    /// logged.
    pub fn refresh(&self) -> bool {
        let stamp = self.stamp();
        let last = {
            let state = lock(&self.state);
            if state.0 == Some(stamp) {
                return false;
            }
            Arc::clone(&state.1)
        };
        let now = match self.text() {
            Ok(text) => read(&text, &last),
            Err(e) => Loaded {
                problems: vec![Problem {
                    key: String::new(),
                    line: None,
                    message: format!("can't be read: {e}"),
                }],
                broken: true,
                ..(*last).clone()
            },
        };
        for p in now.problems.iter().filter(|p| !last.problems.contains(p)) {
            term::warn(&format!("{}: {}", describe(&self.path, p), p.message));
        }
        let changed = now != *last;
        *lock(&self.state) = (Some(stamp), Arc::new(now));
        if changed {
            self.generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        changed
    }

    /// Sets `key` (dotted) to `value`; null removes it. Its default removes it too, unless you
    /// wrote it yourself: then it stays, at the default. Comments and order in the file are kept.
    ///
    /// # Errors
    /// When the key or value is wrong, or the file doesn't parse or can't be written.
    pub fn set(&self, store: &Store, key: &str, value: &Value) -> Result<(), String> {
        self.set_many(store, &[(key.to_owned(), value.clone())])
    }

    /// [`ConfigFile::set`] for each key in turn, written as one change: a reader sees all of them
    /// or none, and none is written when any is wrong.
    ///
    /// # Errors
    /// As [`ConfigFile::set`], for the first key that can't be set.
    pub fn set_many(&self, store: &Store, changes: &[(String, Value)]) -> Result<(), String> {
        let _one = lock(&self.writing);
        let _all = self.lock_file()?;
        let text = self
            .text()
            .map_err(|e| format!("Couldn't read {}: {e}", term::tilde(&self.path)))?;
        let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
            let line = e.span().map_or(1, |s| line_of(&text, s.start));
            format!(
                "Fix {} line {line} first: {}",
                term::tilde(&self.path),
                e.message()
            )
        })?;
        let mut current = serde_json::to_value(&self.loaded().config).unwrap_or_default();
        let defaults = serde_json::to_value(Config::default()).unwrap_or_default();
        let mut written: BTreeSet<String> =
            serde_json::from_value(store.setting(WRITTEN)).unwrap_or_default();
        for (key, value) in changes {
            let path = undotted(key).ok_or_else(|| format!("\"{key}\" isn't a key"))?;
            let key = dotted(&path);
            let default = get_at(&defaults, &path).cloned();
            let was_there = toml_get(doc.as_table(), &path).is_some();
            if value.is_null() || Some(value) == default.as_ref() {
                if value.is_null() || written.contains(&key) || !was_there {
                    toml_put(doc.as_table_mut(), &path, None)?;
                    remove_at(&mut current, &path);
                    written.retain(|k| k != &key && !k.starts_with(&format!("{key}.")));
                } else if let Some(d) = &default {
                    toml_put(doc.as_table_mut(), &path, Some(to_toml(d)?))?;
                    set_at(&mut current, &path, d.clone());
                } else {
                    toml_put(doc.as_table_mut(), &path, None)?;
                    remove_at(&mut current, &path);
                }
            } else {
                current = accept(&current, &path, value).map_err(|e| format!("{key}: {e}"))?;
                toml_put(doc.as_table_mut(), &path, Some(to_toml(value)?))?;
                if !was_there {
                    written.insert(key.clone());
                }
            }
        }
        let mut out = doc.to_string();
        if text.trim().is_empty() {
            out = format!("{HEADER}{out}");
        }
        self.write(&out)?;
        store
            .set_setting(WRITTEN, &json!(written))
            .map_err(|e| e.to_string())?;
        self.refresh();
        Ok(())
    }

    /// `config.toml.lock` beside the file, held until it is dropped: one nit at a time reads the
    /// file and writes it back, so a key another nit just saved isn't written over.
    fn lock_file(&self) -> Result<std::fs::File, String> {
        let dir = self.path.parent().ok_or("config.toml has no folder")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let file = std::fs::File::create(self.path.with_extension("toml.lock"))
            .map_err(|e| e.to_string())?;
        file.lock().map_err(|e| e.to_string())?;
        Ok(file)
    }

    /// Writes the file ([`write_whole`]), and the schema beside it. A config.toml that is a link
    /// (kept in a dotfiles folder) stays one: the file it names is the one written.
    fn write(&self, text: &str) -> Result<(), String> {
        let file = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        write_whole(&file, text).map_err(|e| e.to_string())?;
        self.write_schema();
        Ok(())
    }

    /// config.schema.json beside config.toml, for editors; rewritten only when it differs.
    pub fn write_schema(&self) {
        let Some(dir) = self.path.parent() else {
            return;
        };
        let file = dir.join("config.schema.json");
        let text = serde_json::to_string_pretty(schema()).unwrap_or_default();
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) && dir.is_dir() {
            let _ = std::fs::write(file, text);
        }
    }

    /// Creates config.toml with its header when there's none, for opening in an editor.
    ///
    /// # Errors
    /// When it can't be written.
    pub fn ensure(&self) -> Result<(), String> {
        let _one = lock(&self.writing);
        let _all = self.lock_file()?;
        if self.path.exists() {
            return Ok(());
        }
        self.write(HEADER)
    }
}

fn describe(path: &Path, p: &Problem) -> String {
    let at = p.line.map_or_else(String::new, |l| format!(":{l}"));
    let key = if p.key.is_empty() {
        String::new()
    } else {
        format!(" {}", p.key)
    };
    format!("{}{at}{key}", term::tilde(path))
}

fn toml_get<'a>(
    table: &'a dyn toml_edit::TableLike,
    path: &[String],
) -> Option<&'a toml_edit::Item> {
    let (last, parents) = path.split_last()?;
    let mut t = table;
    for seg in parents {
        t = t.get(seg)?.as_table_like()?;
    }
    t.get(last)
}

/// Puts `item` at `path` (or removes it), making the tables on the way as implicit ones, so no
/// empty `[diff]` header appears above `[diff.hide]`.
fn toml_put(
    table: &mut dyn toml_edit::TableLike,
    path: &[String],
    item: Option<toml_edit::Item>,
) -> Result<(), String> {
    let Some((first, rest)) = path.split_first() else {
        return Ok(());
    };
    if rest.is_empty() {
        match item {
            Some(mut item) => {
                // A value you wrote keeps its comment.
                if let (Some(toml_edit::Item::Value(old)), toml_edit::Item::Value(new)) =
                    (table.get(first), &mut item)
                {
                    *new.decor_mut() = old.decor().clone();
                }
                table.insert(first, item);
            }
            None => {
                table.remove(first);
            }
        }
        return Ok(());
    }
    if table.get(first).is_none() {
        if item.is_none() {
            return Ok(());
        }
        let mut t = toml_edit::Table::new();
        t.set_implicit(true);
        table.insert(first, toml_edit::Item::Table(t));
    }
    let child = table
        .get_mut(first)
        .and_then(toml_edit::Item::as_table_like_mut)
        .ok_or_else(|| {
            format!(
                "{} isn't a table in the file",
                dotted(std::slice::from_ref(first))
            )
        })?;
    let removing = item.is_none();
    toml_put(child, rest, item)?;
    // A table a removal left empty goes too, unless it carries a comment of yours.
    let emptied = table.get(first).is_some_and(|i| match i {
        toml_edit::Item::Table(t) => {
            t.is_empty()
                && !t
                    .decor()
                    .prefix()
                    .and_then(toml_edit::RawString::as_str)
                    .is_some_and(|p| p.contains('#'))
        }
        _ => false,
    });
    if removing && emptied {
        table.remove(first);
    }
    Ok(())
}

fn to_toml(v: &Value) -> Result<toml_edit::Item, String> {
    fn value(v: &Value) -> Result<toml_edit::Value, String> {
        Ok(match v {
            Value::Bool(b) => (*b).into(),
            Value::Number(n) => match (n.as_i64(), n.as_f64()) {
                (Some(i), _) => i.into(),
                (None, Some(f)) => f.into(),
                _ => return Err("a number TOML can't hold".into()),
            },
            Value::String(s) => s.as_str().into(),
            Value::Array(items) => {
                let mut a = toml_edit::Array::new();
                for i in items {
                    a.push(value(i)?);
                }
                toml_edit::Value::Array(a)
            }
            // A server's extensions and the options it starts with: `{ nix = "nix" }`.
            Value::Object(fields) => {
                let mut t = toml_edit::InlineTable::new();
                for (k, v) in fields {
                    t.insert(k, value(v)?);
                }
                toml_edit::Value::InlineTable(t)
            }
            Value::Null => return Err("not a value config.toml can hold".into()),
        })
    }
    value(v).map(toml_edit::Item::Value)
}
