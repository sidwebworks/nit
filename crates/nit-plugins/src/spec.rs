//! What a plugin declares, read without running any callback: `plugin.lua` runs in a restricted
//! VM that can only register contributions, so listing plugins never runs their code's effects.

use mlua::{Error, Lua, LuaOptions, StdLib, Table, Value, VmState};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// Reading a spec stops here: it only builds records. By the clock, so it leaves room for a busy
/// machine: a plugin stopped here is broken until its files change.
const READ_TIME: Duration = Duration::from_secs(1);
const READ_MEMORY: usize = 8 << 20;

/// The registration API shared by the metadata VM and the worker VM.
const REGISTRATION: &str = include_str!("registration.luau");

/// How a plugin declares what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// `return nit.plugin({ commands = { { ..., run = function() end } } })`.
    Legacy,
    /// `nit.plugin`, `nit.command`, `nit.check`, and `nit.scanner` calls in `plugin.lua`.
    Registered,
}

/// What nit knows of a plugin before it executes any callback.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// Its folder's name, which the plugin repeats.
    pub name: String,
    pub version: String,
    pub description: String,
    pub commands: Vec<Command>,
    /// Check callbacks run over changed files.
    pub checks: Vec<Check>,
    /// Forges it provides for repositories on its hosts.
    pub forges: Vec<Forge>,
    /// Security scanners it adds, beside those nit knows.
    pub scanners: Vec<Scanner>,
    /// Capabilities the plugin asked for (`process`), needed by host functions that reach out.
    pub permissions: Vec<String>,
    /// The defaults each `nit.options { key = value }` declares, for editing in Settings.
    pub options: BTreeMap<String, serde_json::Value>,
    /// Which declaration style read it.
    pub(crate) style: Style,
    /// What's wrong but doesn't stop it: a misspelt field, a command left out.
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "testing", derive(ts_rs::TS), ts(rename = "PluginCommand"))]
pub struct Command {
    /// `linear.open`: the plugin's name, a dot, and the command's own.
    pub id: String,
    pub title: String,
    pub keys: Vec<String>,
    pub when: When,
}

/// A file check a plugin declares: nit runs its callback on changed files matching its filters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// `<plugin>.<id>`.
    pub id: String,
    pub title: String,
    pub paths: Vec<String>,
    pub languages: Vec<String>,
}

/// A forge a plugin provides for repositories on its hosts.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Forge {
    /// The plugin's name for a core forge, else `<plugin>.<id>`.
    pub id: String,
    pub title: String,
    /// Host names or `*.host` patterns that belong to this forge.
    pub hosts: Vec<String>,
    /// Contract methods it provides, like `pull_request` and `post_review`.
    pub methods: Vec<String>,
    /// Review verdict events its `post_review` takes.
    pub events: Vec<String>,
    /// How viewed files reach the forge: `none`, `graphql` or `full`.
    pub viewed: String,
    /// True for a forge from a bundled core plugin.
    pub core: bool,
}

/// A security scanner a plugin adds: a program nit runs in the review's checkout, as it runs
/// the scanners it knows, which prints its findings as SARIF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scanner {
    /// `<plugin>.<id>`: the plugin's name, a dot, and the scanner's own. A core plugin's scanner
    /// can keep the plugin's own name.
    pub id: String,
    /// What the page calls it.
    pub name: String,
    /// The program, by name on your PATH or by its full path, then its arguments.
    pub command: Vec<String>,
    /// What it looks for, in a few words.
    pub about: String,
    /// The command that installs it on this system, when there is one.
    pub install: Option<String>,
    /// Where its own install guide is.
    pub link: Option<String>,
    /// Exit codes that, with nothing printed, mean there was nothing to scan.
    pub nothing_to_scan: Vec<i32>,
    /// True for a scanner from a bundled core plugin.
    pub core: bool,
    /// Its arguments come from a Lua function, run when a scan starts with options and checkout.
    pub dynamic_args: bool,
}

/// Where a command can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "testing", derive(ts_rs::TS), ts(rename = "PluginWhen"))]
pub enum When {
    /// With a review open.
    Review,
    /// Anywhere.
    Global,
}

/// The fields a spec may have. Those after `options` are for what nit doesn't run yet: they're
/// accepted, so a plugin written for later loads now.
const FIELDS: &[&str] = &[
    "name",
    "version",
    "nit",
    "description",
    "commands",
    "scanners",
    "options",
    "permissions",
    "panels",
    "viewers",
    "checks",
    "tools",
    "on",
    "actions",
    "setup",
    "health",
    "depends",
    "exports",
];
const COMMAND_FIELDS: &[&str] = &["id", "title", "keys", "when", "menus", "run"];
const PLUGIN_FIELDS: &[&str] = &["api", "name", "version", "description", "permissions"];
const CALL_COMMAND_FIELDS: &[&str] = &["title", "keys", "when"];
const CALL_SCANNER_FIELDS: &[&str] = &[
    "title",
    "name",
    "program",
    "args",
    "about",
    "install",
    "link",
    "nothing_to_scan",
];
const CALL_CHECK_FIELDS: &[&str] = &["title", "paths", "languages"];
const CALL_FORGE_FIELDS: &[&str] = &["title", "hosts", "methods", "events", "viewed"];
const FORGE_METHODS: &[&str] = crate::forge::METHODS;
const FORGE_EVENTS: &[&str] = &["comment", "approve", "request_changes"];
const SCANNER_FIELDS: &[&str] = &["id", "name", "command"];
const OPTION_FIELDS: &[&str] = &[
    "key",
    "type",
    "label",
    "hint",
    "default",
    "placeholder",
    "min",
    "max",
    "choices",
    "multiple",
    "folder",
    "get_one",
    "show_if",
];

/// Whether `dir` holds a plugin declaration, even a broken one.
pub(crate) fn has_entry(dir: &Path) -> bool {
    dir.join("plugin.lua").is_file()
}

/// Reads a plugin from its folder, manifest or legacy.
pub(crate) fn read_installed(dir: &Path) -> Result<Spec, String> {
    let file = dir.join("plugin.lua");
    let source = std::fs::read_to_string(&file).map_err(|e| {
        let folder = dir
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        format!("{folder}/plugin.lua can't be read: {e}")
    })?;
    read(dir, &source)
}

/// Reads `<dir>/plugin.lua`. An error is why the plugin can't be used at all, with its file and
/// line where Lua gave one.
pub fn read(dir: &Path, source: &str) -> Result<Spec, String> {
    let name = dir
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    parse(source, Some(&name), &name, Some(READ_TIME))
}

/// Reads a bundled plugin's source, which has no folder of its own. Never stopped: it is nit's
/// own code, and is read once, so GitHub would be gone until nit restarts.
pub(crate) fn read_named(name: &str, source: &str) -> Result<Spec, String> {
    parse(source, Some(name), name, None)
}

/// Reads a plugin source from a folder not yet named after it: what `plugin add` needs before it
/// knows which folder to install under.
pub(crate) fn inspect(source: &str) -> Result<Spec, String> {
    parse(source, None, "plugin", Some(READ_TIME))
}

/// Installs the registration API a `plugin.lua` uses, returning its `nit` table and registry.
///
/// # Errors
/// When the registration chunk can't be built.
pub(crate) fn install_registration(lua: &Lua) -> mlua::Result<(Table, Table)> {
    let bundle: Table = lua
        .load(REGISTRATION)
        .set_name("=nit registration")
        .eval()?;
    let nit: Table = bundle.get("nit")?;
    let registry: Table = bundle.get("registry")?;
    lua.globals().set("nit", nit.clone())?;
    Ok((nit, registry))
}

/// Whether `name` can be a plugin's folder: one plain path component, not hidden.
pub(crate) fn plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\'])
}

/// The defaults a plugin declares with `nit.options { key = value }`, read from the registry the
/// metadata VM filled. Keys must be text; a default is text, a number, a boolean or a table.
fn option_defaults(registry: &Table) -> mlua::Result<BTreeMap<String, serde_json::Value>> {
    let mut out = BTreeMap::new();
    let Some(defaults) = registry.get::<Option<Table>>("options")? else {
        return Ok(out);
    };
    for pair in defaults.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = key else {
            continue;
        };
        out.insert(key.to_string_lossy(), option_to_json(&value));
    }
    Ok(out)
}

/// A Lua value a default may be, as JSON.
fn option_to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Boolean(b) => serde_json::Value::Bool(*b),
        Value::Integer(i) => serde_json::Value::Number((*i).into()),
        Value::Number(n) => serde_json::Number::from_f64(*n)
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
        Value::String(s) => serde_json::Value::String(s.to_string_lossy()),
        Value::Table(t) => option_table_to_json(t),
        // `nil`, and anything a default can't be (a function, a thread): no value.
        _ => serde_json::Value::Null,
    }
}

/// A Lua table as JSON: a list when its keys are 1..n, else an object with text or number keys.
fn option_table_to_json(t: &Table) -> serde_json::Value {
    let pairs: Vec<(Value, Value)> = t.pairs::<Value, Value>().flatten().collect();
    let len = t.raw_len();
    let is_array = !pairs.is_empty()
        && pairs.len() == len
        && pairs.iter().all(|(key, _)| {
            matches!(key, Value::Integer(i) if *i >= 1 && usize::try_from(*i).is_ok_and(|i| i <= len))
        });
    if is_array {
        let mut out = vec![serde_json::Value::Null; len];
        for (key, value) in pairs {
            let Value::Integer(i) = key else { continue };
            if let Ok(i) = usize::try_from(i) {
                if i >= 1 && i <= out.len() {
                    out[i - 1] = option_to_json(&value);
                }
            }
        }
        return serde_json::Value::Array(out);
    }
    let mut map = serde_json::Map::new();
    for (key, value) in pairs {
        let key = match key {
            Value::String(s) => s.to_string_lossy(),
            Value::Integer(i) => i.to_string(),
            _ => continue,
        };
        map.insert(key, option_to_json(&value));
    }
    serde_json::Value::Object(map)
}

fn parse(
    source: &str,
    expected: Option<&str>,
    at: &str,
    limit: Option<Duration>,
) -> Result<Spec, String> {
    let lua = Lua::new_with(
        StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8 | StdLib::BIT,
        LuaOptions::new(),
    )
    .map_err(|e| e.to_string())?;
    let registry = powerless(&lua, limit).map_err(|e| e.to_string())?;
    let result: Value = lua
        .load(source)
        .set_name(format!("@{at}/plugin.lua"))
        .eval()
        .map_err(|e| first_line(&e.to_string()))?;

    let commands = registry
        .get::<Table>("commands")
        .map_err(|e| e.to_string())?;
    let scanners = registry
        .get::<Table>("scanners")
        .map_err(|e| e.to_string())?;
    let checks = registry.get::<Table>("checks").map_err(|e| e.to_string())?;
    let forges = registry.get::<Table>("forges").map_err(|e| e.to_string())?;
    let registered = commands.raw_len() > 0
        || scanners.raw_len() > 0
        || checks.raw_len() > 0
        || forges.raw_len() > 0
        || registry.get::<Value>("options").is_ok_and(|v| !v.is_nil());
    let returned = match &result {
        Value::Table(t) => Some(t.clone()),
        Value::Nil => None,
        other => {
            return Err(format!(
                "plugin.lua returned a {}, not a table or nothing",
                other.type_name()
            ))
        }
    };
    let registered_return = returned.as_ref().is_none_or(|t| {
        let has_api = t.get::<Value>("api").is_ok_and(|v| !v.is_nil());
        let has_legacy = t.get::<Value>("commands").is_ok_and(|v| !v.is_nil())
            || t.get::<Value>("scanners").is_ok_and(|v| !v.is_nil());
        has_api && !has_legacy
    });
    if registered || registered_return {
        return parse_registered(&registry, expected, source);
    }
    let table = returned.ok_or("plugin.lua returned nothing")?;
    let declared: Option<String> = table.get("name").map_err(|e| first_line(&e.to_string()))?;
    check_name(declared.as_deref(), expected)?;
    let name = declared.ok_or("the spec has no name")?;
    gather(&table, &name, source).map_err(|e| first_line(&e.to_string()))
}

fn check_name(declared: Option<&str>, expected: Option<&str>) -> Result<String, String> {
    if let Some(folder) = expected {
        if declared != Some(folder) {
            return Err(format!(
                "the spec's name is {} but its folder is \"{folder}\": they must be the same",
                declared.map_or_else(|| "missing".into(), |d| format!("\"{d}\""))
            ));
        }
    }
    let name = declared.ok_or("the spec has no name")?;
    if !plain_name(name) {
        return Err(format!(
            "the spec's name \"{name}\" can't be a folder name: use letters, digits and dashes, without slashes or a leading dot"
        ));
    }
    Ok(name.to_string())
}

/// The VM a spec is read in: only registration and pure functions are reachable, `nit.*` outside
/// a callback explains itself, and it stops at `limit` or 8 MB.
fn powerless(lua: &Lua, limit: Option<Duration>) -> mlua::Result<Table> {
    lua.set_memory_limit(READ_MEMORY)?;
    let (nit, registry) = install_registration(lua)?;
    nit.set(
        "error",
        lua.create_function(|_, (_, message): (Value, String)| Ok(message))?,
    )?;
    // In Lua, so the error says the plugin's line that asked.
    let refuse: Table = lua
        .load(
            r"return { __index = function(_, key)
                error(`nit.{key} can't be used at the top of a plugin file: nit reads that part without running the plugin. Use it inside a command`, 2)
            end }",
        )
        .set_name("=nit")
        .eval()?;
    nit.set_metatable(Some(refuse))?;
    lua.globals().set("nit", nit)?;
    lua.globals().set(
        "require",
        lua.create_function(|lua, module: String| {
            if module == "nit" {
                return lua.globals().get::<Table>("nit");
            }
            Err(Error::runtime(format!(
                "require(\"{module}\") can't be used at the top of plugin.lua: require it inside a callback"
            )))
        })?,
    )?;
    lua.sandbox(true)?;
    let started = Instant::now();
    lua.set_interrupt(move |_| {
        if limit.is_some_and(|limit| started.elapsed() > limit) {
            Err(Error::runtime("reading the spec took longer than a second"))
        } else {
            Ok(VmState::Continue)
        }
    });
    Ok(registry)
}

fn gather(t: &Table, name: &str, source: &str) -> mlua::Result<Spec> {
    let declared: Option<String> = t.get("name")?;
    if declared.as_deref() != Some(name) {
        return Err(Error::runtime(format!(
            "the spec's name is {} but its folder is \"{name}\": they must be the same",
            declared.map_or_else(|| "missing".into(), |d| format!("\"{d}\""))
        )));
    }
    let mut problems = unknown(t, FIELDS, "the spec", source)?;
    let mut commands = vec![];
    if let Some(list) = t.get::<Option<Table>>("commands")? {
        for (i, c) in list.sequence_values::<Table>().enumerate() {
            let c = c?;
            let at = format!("commands[{}]", i + 1);
            problems.extend(unknown(&c, COMMAND_FIELDS, &at, source)?);
            match command(&c, name) {
                Ok(cmd) => commands.push(cmd),
                Err(why) => problems.push(format!("{at} is left out: {why}")),
            }
        }
    }
    let mut scanners: Vec<Scanner> = vec![];
    if let Some(list) = t.get::<Option<Table>>("scanners")? {
        for (i, c) in list.sequence_values::<Table>().enumerate() {
            let c = c?;
            let at = format!("scanners[{}]", i + 1);
            problems.extend(unknown(&c, SCANNER_FIELDS, &at, source)?);
            match scanner(&c, name) {
                Ok(found) if scanners.iter().any(|s| s.id == found.id) => problems.push(format!(
                    "{} is declared twice: the second is left out",
                    found.id
                )),
                Ok(found) => scanners.push(found),
                Err(why) => problems.push(format!("{at} is left out: {why}")),
            }
        }
    }
    if let Some(list) = t.get::<Option<Table>>("options")? {
        for (i, o) in list.sequence_values::<Table>().enumerate() {
            problems.extend(unknown(
                &o?,
                OPTION_FIELDS,
                &format!("options[{}]", i + 1),
                source,
            )?);
        }
    }
    let permissions = permitted(t, &mut problems)?;
    let mut seen = std::collections::HashSet::new();
    commands.retain(|c| {
        let first = seen.insert(c.id.clone());
        if !first {
            problems.push(format!(
                "{} is declared twice: the second is left out",
                c.id
            ));
        }
        first
    });
    Ok(Spec {
        name: name.to_string(),
        version: t.get::<Option<String>>("version")?.unwrap_or_default(),
        description: t.get::<Option<String>>("description")?.unwrap_or_default(),
        commands,
        checks: vec![],
        forges: vec![],
        scanners,
        permissions,
        options: BTreeMap::new(),
        style: Style::Legacy,
        problems,
    })
}

#[allow(
    clippy::too_many_lines,
    reason = "one pass over a plugin's declarations"
)]
fn parse_registered(
    registry: &Table,
    expected: Option<&str>,
    source: &str,
) -> Result<Spec, String> {
    let meta = registry
        .get::<Option<Table>>("meta")
        .map_err(|e| first_line(&e.to_string()))?
        .ok_or("plugin.lua didn't call nit.plugin { ... }")?;
    let mut problems = unknown(&meta, PLUGIN_FIELDS, "nit.plugin", source)
        .map_err(|e| first_line(&e.to_string()))?;
    let declared: Option<String> = meta.get("name").map_err(|e| first_line(&e.to_string()))?;
    let name = check_name(declared.as_deref(), expected).map_err(|e| first_line(&e))?;
    let api = meta
        .get::<Option<Value>>("api")
        .map_err(|e| first_line(&e.to_string()))?;
    match api {
        None | Some(Value::Integer(1)) => {}
        Some(other) => {
            return Err(format!(
                "api must be 1, not {other:?}; this nit reads API version 1"
            ))
        }
    }

    let mut commands = vec![];
    let registered_commands = registry
        .get::<Table>("commands")
        .map_err(|e| first_line(&e.to_string()))?;
    for entry in registered_commands.sequence_values::<Table>() {
        let entry = entry.map_err(|e| first_line(&e.to_string()))?;
        let raw: String = entry.get("id").map_err(|e| first_line(&e.to_string()))?;
        match contribution_id(&name, &raw).and_then(|id| call_command(&id, &entry, source)) {
            Ok(cmd) => commands.push(cmd),
            Err(why) => problems.push(format!("nit.command({raw:?}) is left out: {why}")),
        }
    }
    let mut checks = vec![];
    let registered_checks = registry
        .get::<Table>("checks")
        .map_err(|e| first_line(&e.to_string()))?;
    for entry in registered_checks.sequence_values::<Table>() {
        let entry = entry.map_err(|e| first_line(&e.to_string()))?;
        let raw: String = entry.get("id").map_err(|e| first_line(&e.to_string()))?;
        match contribution_id(&name, &raw).and_then(|id| call_check(&id, &entry, source)) {
            Ok(found) => {
                if checks.iter().any(|c: &Check| c.id == found.id) {
                    problems.push(format!(
                        "{} is declared twice: the second is left out",
                        found.id
                    ));
                } else {
                    checks.push(found);
                }
            }
            Err(why) => problems.push(format!("nit.check({raw:?}) is left out: {why}")),
        }
    }
    let mut scanners = vec![];
    let registered_scanners = registry
        .get::<Table>("scanners")
        .map_err(|e| first_line(&e.to_string()))?;
    for entry in registered_scanners.sequence_values::<Table>() {
        let entry = entry.map_err(|e| first_line(&e.to_string()))?;
        let raw: String = entry.get("id").map_err(|e| first_line(&e.to_string()))?;
        match scanner_id(&name, &raw).and_then(|id| call_scanner(&id, &entry, source)) {
            Ok(found) => {
                if scanners.iter().any(|s: &Scanner| s.id == found.id) {
                    problems.push(format!(
                        "{} is declared twice: the second is left out",
                        found.id
                    ));
                } else {
                    scanners.push(found);
                }
            }
            Err(why) => problems.push(format!("nit.scanner({raw:?}) is left out: {why}")),
        }
    }
    let mut forges = vec![];
    let registered_forges = registry
        .get::<Table>("forges")
        .map_err(|e| first_line(&e.to_string()))?;
    for entry in registered_forges.sequence_values::<Table>() {
        let entry = entry.map_err(|e| first_line(&e.to_string()))?;
        let raw: String = entry.get("id").map_err(|e| first_line(&e.to_string()))?;
        match forge_id(&name, &raw).and_then(|id| call_forge(&id, &entry, source, &mut problems)) {
            Ok(found) => {
                if forges.iter().any(|f: &Forge| f.id == found.id) {
                    problems.push(format!(
                        "{} is declared twice: the second is left out",
                        found.id
                    ));
                } else {
                    forges.push(found);
                }
            }
            Err(why) => problems.push(format!("nit.forge({raw:?}) is left out: {why}")),
        }
    }
    let permissions = permitted(&meta, &mut problems).map_err(|e| first_line(&e.to_string()))?;
    let options = option_defaults(registry).map_err(|e| first_line(&e.to_string()))?;
    let mut seen = std::collections::HashSet::new();
    commands.retain(|c| {
        let first = seen.insert(c.id.clone());
        if !first {
            problems.push(format!(
                "{} is declared twice: the second is left out",
                c.id
            ));
        }
        first
    });
    Ok(Spec {
        name,
        version: meta
            .get::<Option<String>>("version")
            .map_err(|e| first_line(&e.to_string()))?
            .unwrap_or_default(),
        description: meta
            .get::<Option<String>>("description")
            .map_err(|e| first_line(&e.to_string()))?
            .unwrap_or_default(),
        commands,
        checks,
        forges,
        scanners,
        permissions,
        options,
        style: Style::Registered,
        problems,
    })
}

/// A forge's full id: `<plugin>.<suffix>`, or the plugin's own name for a core forge whose
/// forge keeps its name.
pub(crate) fn forge_id(plugin: &str, given: &str) -> Result<String, String> {
    if given == plugin {
        return Ok(plugin.to_string());
    }
    contribution_id(plugin, given)
}

fn call_forge(
    id: &str,
    entry: &Table,
    source: &str,
    problems: &mut Vec<String>,
) -> Result<Forge, String> {
    let opts = entry
        .get::<Table>("opts")
        .map_err(|e| first_line(&e.to_string()))?;
    let misspelt =
        unknown(&opts, CALL_FORGE_FIELDS, id, source).map_err(|e| first_line(&e.to_string()))?;
    if !misspelt.is_empty() {
        return Err(misspelt.join("; "));
    }
    let suffix = id
        .rsplit_once('.')
        .map_or_else(|| id.to_string(), |(_, s)| s.to_string());
    let title = opts
        .get::<Option<String>>("title")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| human_title(&suffix));
    let hosts = string_list(&opts, "hosts")?;
    if hosts.is_empty() {
        return Err("it has no hosts".into());
    }
    for host in &hosts {
        let plain = !host.is_empty()
            && !host.contains(char::is_whitespace)
            && !host.contains('/')
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '*' | ':'));
        if !plain {
            return Err(format!("its host {host:?} isn't a host name"));
        }
    }
    let callbacks = entry
        .get::<Table>("callbacks")
        .map_err(|e| first_line(&e.to_string()))?;
    let methods = forge_methods(id, &opts, &callbacks, problems)?;
    let events = string_list(&opts, "events")?;
    if let Some(event) = events.iter().find(|e| !FORGE_EVENTS.contains(&e.as_str())) {
        return Err(format!(
            "its event {event:?} isn't one nit knows: use one of {}",
            FORGE_EVENTS.join(", ")
        ));
    }
    let viewed = opts
        .get::<Option<String>>("viewed")
        .ok()
        .flatten()
        .unwrap_or_else(|| "none".into());
    if !matches!(viewed.as_str(), "none" | "graphql" | "full") {
        return Err(format!(
            "viewed = {viewed:?} isn't supported: use \"none\", \"graphql\" or \"full\""
        ));
    }
    Ok(Forge {
        id: id.to_string(),
        title,
        hosts,
        methods,
        events,
        viewed,
        core: false,
    })
}

/// The permissions a spec asked for, keeping the ones nit knows and saying what it doesn't.
fn permitted(meta: &Table, problems: &mut Vec<String>) -> mlua::Result<Vec<String>> {
    let asked = match meta.get::<Value>("permissions")? {
        Value::Nil => vec![],
        Value::String(s) => vec![s.to_string_lossy()],
        Value::Table(list) => list
            .sequence_values::<String>()
            .map(|s| s.map_err(|e| first_line(&e.to_string())))
            .collect::<Result<Vec<_>, _>>()
            .map_err(Error::runtime)?,
        other => {
            problems.push(format!(
                "permissions must be text or a list of text, not a {}",
                other.type_name()
            ));
            vec![]
        }
    };
    let mut kept = vec![];
    for permission in asked {
        if permission == "process" || permission == "http" {
            kept.push(permission);
        } else {
            problems.push(format!(
                "permission \"{permission}\" isn't supported: use \"process\" or \"http\""
            ));
        }
    }
    Ok(kept)
}

fn call_check(id: &str, entry: &Table, source: &str) -> Result<Check, String> {
    let opts = entry
        .get::<Table>("opts")
        .map_err(|e| first_line(&e.to_string()))?;
    let problems =
        unknown(&opts, CALL_CHECK_FIELDS, id, source).map_err(|e| first_line(&e.to_string()))?;
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    if !matches!(entry.get::<Value>("run"), Ok(Value::Function(_))) {
        return Err("it has no function".into());
    }
    let suffix = id
        .rsplit_once('.')
        .map_or_else(|| id.to_string(), |(_, s)| s.to_string());
    let title = opts
        .get::<Option<String>>("title")
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| human_title(&suffix));
    let paths = string_list(&opts, "paths")?;
    for pattern in &paths {
        globset::GlobBuilder::new(pattern)
            .literal_separator(true)
            .backslash_escape(false)
            .build()
            .map_err(|e| format!("its path pattern {pattern:?} isn't a glob: {e}"))?;
    }
    Ok(Check {
        id: id.to_string(),
        title,
        paths,
        languages: string_list(&opts, "languages")?,
    })
}

fn string_list(opts: &Table, key: &str) -> Result<Vec<String>, String> {
    match opts.get::<Value>(key) {
        Ok(Value::String(s)) => Ok(vec![s.to_string_lossy()]),
        Ok(Value::Table(list)) => list
            .sequence_values::<String>()
            .collect::<mlua::Result<_>>()
            .map_err(|_| format!("its {key} must be text or a list of text")),
        Ok(Value::Nil) | Err(_) => Ok(vec![]),
        _ => Err(format!("its {key} must be text or a list of text")),
    }
}

/// A contribution's full id: `<plugin>.<suffix>`. A suffix already prefixed is accepted.
pub(crate) fn contribution_id(plugin: &str, given: &str) -> Result<String, String> {
    let prefix = format!("{plugin}.");
    let suffix = given.strip_prefix(&prefix).unwrap_or(given);
    if suffix.is_empty()
        || !suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "its name {given:?} must be letters, digits, - or _"
        ));
    }
    Ok(format!("{prefix}{suffix}"))
}

fn call_command(id: &str, entry: &Table, source: &str) -> Result<Command, String> {
    let opts = entry
        .get::<Table>("opts")
        .map_err(|e| first_line(&e.to_string()))?;
    let problems =
        unknown(&opts, CALL_COMMAND_FIELDS, id, source).map_err(|e| first_line(&e.to_string()))?;
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    if !matches!(entry.get::<Value>("run"), Ok(Value::Function(_))) {
        return Err("it has no function".into());
    }
    let suffix = id
        .rsplit_once('.')
        .map_or_else(|| id.to_string(), |(_, s)| s.to_string());
    let title = opts
        .get::<Option<String>>("title")
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| human_title(&suffix));
    let keys = match opts.get::<Value>("keys") {
        Ok(Value::String(s)) => vec![s.to_string_lossy()],
        Ok(Value::Table(list)) => list
            .sequence_values::<String>()
            .collect::<mlua::Result<_>>()
            .map_err(|_| "its keys must be text, like \"g l\"")?,
        _ => vec![],
    };
    let when = match opts.get::<Option<String>>("when").ok().flatten().as_deref() {
        None | Some("global") => When::Global,
        Some("review") => When::Review,
        Some(other) => {
            return Err(format!(
                "when = \"{other}\" isn't supported yet: use \"review\" or \"global\""
            ))
        }
    };
    Ok(Command {
        id: id.to_string(),
        title,
        keys,
        when,
    })
}

fn call_scanner(id: &str, entry: &Table, source: &str) -> Result<Scanner, String> {
    let opts = entry
        .get::<Table>("opts")
        .map_err(|e| first_line(&e.to_string()))?;
    let problems =
        unknown(&opts, CALL_SCANNER_FIELDS, id, source).map_err(|e| first_line(&e.to_string()))?;
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let program = opts
        .get::<Option<String>>("program")
        .map_err(|e| first_line(&e.to_string()))?
        .filter(|s| !s.trim().is_empty())
        .ok_or("it has no program")?;
    let (args, dynamic_args) = match opts.get::<Value>("args") {
        Ok(Value::Table(list)) => (
            list.sequence_values::<String>()
                .collect::<mlua::Result<_>>()
                .map_err(|_| "its args must be a list of words")?,
            false,
        ),
        Ok(Value::Function(_)) => (vec![], true),
        Ok(Value::Nil) | Err(_) => (vec![], false),
        _ => return Err("its args must be a list of words or a function".into()),
    };
    let mut command = vec![program];
    command.extend(args);
    let suffix = id
        .rsplit_once('.')
        .map_or_else(|| id.to_string(), |(_, s)| s.to_string());
    let name = opts
        .get::<Option<String>>("title")
        .ok()
        .flatten()
        .or_else(|| opts.get::<Option<String>>("name").ok().flatten())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| human_title(&suffix));
    let about = opts
        .get::<Option<String>>("about")
        .ok()
        .flatten()
        .map_or_default(|s| s.trim().to_string());
    let install = match opts.get::<Value>("install") {
        Ok(Value::String(s)) if !s.to_string_lossy().trim().is_empty() => Some(s.to_string_lossy()),
        Ok(Value::Table(t)) => install_for(&t),
        _ => None,
    };
    let link = opts
        .get::<Option<String>>("link")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty());
    let nothing_to_scan = match opts.get::<Value>("nothing_to_scan") {
        Ok(Value::Table(list)) => list
            .sequence_values::<i32>()
            .collect::<mlua::Result<_>>()
            .map_err(|_| "its nothing_to_scan must be a list of exit codes")?,
        Ok(Value::Nil) => vec![],
        _ => return Err("its nothing_to_scan must be a list of exit codes".into()),
    };
    Ok(Scanner {
        id: id.to_string(),
        name,
        command,
        about,
        install,
        link,
        nothing_to_scan,
        core: false,
        dynamic_args,
    })
}

/// The install command for this system: `install` as text, or a table by system.
fn install_for(t: &Table) -> Option<String> {
    let system = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        return None;
    };
    t.get::<Option<String>>(system)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
}

/// A forge's methods: those its `methods` lists, or those its callbacks implement.
/// The methods a forge provides: those it has callbacks for. A method `methods` names without a
/// callback is left out and said in `problems`, so a forge never claims one it can't answer.
fn forge_methods(
    id: &str,
    opts: &Table,
    callbacks: &Table,
    problems: &mut Vec<String>,
) -> Result<Vec<String>, String> {
    let not_in_contract = |method: &str| {
        format!(
            "its method {method:?} isn't part of the forge contract: use one of {}",
            FORGE_METHODS.join(", ")
        )
    };
    let declared = string_list(opts, "methods")?;
    if let Some(method) = declared
        .iter()
        .find(|m| !FORGE_METHODS.contains(&m.as_str()))
    {
        return Err(not_in_contract(method));
    }
    let mut methods = vec![];
    for pair in callbacks.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| first_line(&e.to_string()))?;
        let Value::String(key) = key else {
            return Err("its method names must be text".into());
        };
        let method = key.to_string_lossy();
        if !FORGE_METHODS.contains(&method.as_str()) {
            return Err(not_in_contract(&method));
        }
        if !matches!(value, Value::Function(_)) {
            return Err(format!("its method {method} isn't a function"));
        }
        if !declared.is_empty() && !declared.contains(&method) {
            return Err(format!("its method {method} isn't declared in methods"));
        }
        methods.push(method);
    }
    if methods.is_empty() {
        return Err("it has no methods: each is a callback, its third argument".into());
    }
    for method in declared.iter().filter(|m| !methods.contains(m)) {
        problems.push(format!(
            "forge {id}: {method} is in methods but has no callback, so nit doesn't call it"
        ));
    }
    methods.sort();
    methods.dedup();
    Ok(methods)
}

/// A scanner's full id: `<plugin>.<suffix>`, or the plugin's own name for a core plugin whose
/// scanner keeps its name.
pub(crate) fn scanner_id(plugin: &str, given: &str) -> Result<String, String> {
    if given == plugin {
        return Ok(plugin.to_string());
    }
    contribution_id(plugin, given)
}

fn human_title(stem: &str) -> String {
    let spaced = stem.replace(['-', '_'], " ");
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn scanner(c: &Table, plugin: &str) -> Result<Scanner, String> {
    let text = |key: &str| {
        c.get::<Option<String>>(key)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
    };
    let id = text("id").ok_or("it has no id")?;
    let own = id
        .strip_prefix(plugin)
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|rest| !rest.is_empty());
    if !own {
        return Err(format!("its id \"{id}\" must start with \"{plugin}.\""));
    }
    let name = text("name").ok_or("it has no name")?;
    let command: Vec<String> = match c.get::<Value>("command") {
        Ok(Value::Table(list)) => list
            .sequence_values::<String>()
            .collect::<mlua::Result<_>>()
            .map_err(|_| {
                "its command must be a list of words, like { \"my-scanner\", \"--sarif\" }"
            })?,
        _ => {
            return Err(
                "it has no command: a list of words, like { \"my-scanner\", \"--sarif\" }".into(),
            )
        }
    };
    if command.first().is_none_or(|p| p.trim().is_empty()) {
        return Err("its command is empty".into());
    }
    Ok(Scanner {
        id,
        name,
        command,
        about: String::new(),
        install: None,
        link: None,
        nothing_to_scan: vec![],
        core: false,
        dynamic_args: false,
    })
}

fn command(c: &Table, plugin: &str) -> Result<Command, String> {
    let text = |key: &str| {
        c.get::<Option<String>>(key)
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
    };
    let id = text("id").ok_or("it has no id")?;
    let own = id
        .strip_prefix(plugin)
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|rest| !rest.is_empty());
    if !own {
        return Err(format!("its id \"{id}\" must start with \"{plugin}.\""));
    }
    let title = text("title").ok_or("it has no title")?;
    if !matches!(c.get::<Value>("run"), Ok(Value::Function(_))) {
        return Err("it has no run function".into());
    }
    let keys = match c.get::<Value>("keys") {
        Ok(Value::String(s)) => vec![s.to_string_lossy()],
        Ok(Value::Table(list)) => list
            .sequence_values::<String>()
            .collect::<mlua::Result<_>>()
            .map_err(|_| "its keys must be text, like \"g l\"")?,
        _ => vec![],
    };
    let when = match text("when").as_deref() {
        None | Some("global") => When::Global,
        Some("review") => When::Review,
        Some(other) => {
            return Err(format!(
                "when = \"{other}\" isn't supported yet: use \"review\" or \"global\""
            ))
        }
    };
    Ok(Command {
        id,
        title,
        keys,
        when,
    })
}

/// A field nit doesn't know, with its line and the name it most likely meant.
fn unknown(t: &Table, known: &[&str], at: &str, source: &str) -> mlua::Result<Vec<String>> {
    let mut out = vec![];
    for pair in t.pairs::<Value, Value>() {
        let (key, _) = pair?;
        let Value::String(key) = key else { continue };
        let key = key.to_string_lossy();
        if known.contains(&key.as_str()) {
            continue;
        }
        let line = line_of(source, &key).map_or_default(|l| format!("line {l}: "));
        let guess = known
            .iter()
            .map(|k| (distance(k, &key), k))
            .filter(|(d, _)| *d <= 2)
            .min()
            .map_or_default(|(_, k)| format!("; did you mean {k}?"));
        out.push(format!("{line}{at} has no {key}{guess}"));
    }
    out.sort();
    Ok(out)
}

/// The first line that assigns `key`, counted from 1.
fn line_of(source: &str, key: &str) -> Option<usize> {
    source
        .lines()
        .position(|l| {
            l.match_indices(key).any(|(i, _)| {
                let before = l[..i]
                    .chars()
                    .last()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                let after = l[i + key.len()..].trim_start();
                before && after.starts_with('=') && !after.starts_with("==")
            })
        })
        .map(|i| i + 1)
}

/// Edits between two short words.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != *cb));
            diagonal = above;
        }
    }
    row[b.len()]
}

/// An error's first line, with the plugin's file and line where only the traceback has them.
pub(crate) fn first_line(s: &str) -> String {
    let first = s
        .lines()
        .next()
        .unwrap_or("")
        .trim_start_matches("runtime error: ")
        .trim_start_matches("syntax error: ");
    if first.contains(".lua:") || first.contains(".luau:") {
        return first.to_string();
    }
    s.lines()
        .map(str::trim)
        .find(|l| (l.contains(".lua:") || l.contains(".luau:")) && !l.contains("prelude"))
        .and_then(|l| {
            let mut parts = l.splitn(3, ':');
            Some(format!("{}:{}: {first}", parts.next()?, parts.next()?))
        })
        .unwrap_or_else(|| first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, source: &str) -> Result<Spec, String> {
        read(Path::new(name), source)
    }

    #[test]
    fn a_spec_gives_its_commands() {
        let s = spec(
            "linear",
            r#"return nit.plugin({ name = "linear", version = "0.5.0",
                commands = { { id = "linear.open", title = "Open the Linear issue", keys = "g l", when = "review", run = function() end } } })"#,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(
            s.commands,
            vec![Command {
                id: "linear.open".into(),
                title: "Open the Linear issue".into(),
                keys: vec!["g l".into()],
                when: When::Review
            }]
        );
        assert!(s.problems.is_empty(), "{:?}", s.problems);
    }

    #[test]
    fn a_misspelt_field_is_named_with_its_line_and_a_guess() {
        let s = spec(
            "linear",
            "return nit.plugin({\n  name = \"linear\",\n  comands = {},\n})",
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(
            s.problems,
            vec!["line 3: the spec has no comands; did you mean commands?"]
        );
    }

    #[test]
    fn a_command_that_cant_run_is_left_out_and_said() {
        let s = spec(
            "linear",
            r#"return nit.plugin({ name = "linear", commands = {
                { id = "open", title = "Open", run = function() end },
                { id = "linear.copy", title = "Copy" },
                { id = "linear.file", title = "File", when = "file", run = function() end },
            } })"#,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(s.commands, vec![]);
        assert_eq!(
            s.problems,
            vec![
                "commands[1] is left out: its id \"open\" must start with \"linear.\"",
                "commands[2] is left out: it has no run function",
                "commands[3] is left out: when = \"file\" isn't supported yet: use \"review\" or \"global\"",
            ]
        );
    }

    #[test]
    fn the_spec_must_be_named_as_its_folder() {
        let e = spec("linear", r#"return nit.plugin({ name = "jira" })"#).err();
        assert_eq!(
            e.as_deref(),
            Some("the spec's name is \"jira\" but its folder is \"linear\": they must be the same")
        );
    }

    #[test]
    fn the_top_of_a_spec_can_do_nothing() {
        let e = spec(
            "linear",
            "nit.open_url('https://x')\nreturn nit.plugin({ name = 'linear' })",
        )
        .err();
        assert!(
            e.as_deref()
                .is_some_and(|e| e.starts_with("linear/plugin.lua:1: nit.open_url can't be used")),
            "{e:?}"
        );
        let e = spec("linear", "while true do end").err();
        assert!(
            e.as_deref()
                .is_some_and(|e| e.contains("longer than a second")),
            "{e:?}"
        );
        let e = spec("linear", "local s = string.rep('x', 1e8)").err();
        assert!(e.as_deref().is_some_and(|e| e.contains("memory")), "{e:?}");
        let e = spec("linear", "return os.execute('ls')").err();
        assert!(e.is_some());
    }

    #[test]
    fn a_syntax_error_says_where() {
        let e = spec("linear", "return nit.plugin({ name = 'linear',, })").err();
        assert!(
            e.as_deref()
                .is_some_and(|e| e.starts_with("linear/plugin.lua:1:")),
            "{e:?}"
        );
    }

    #[test]
    fn a_plugin_registers_commands_and_scanners() {
        let s = spec(
            "linear",
            r#"
            local nit = require("nit")
            nit.plugin { name = "linear", version = "0.2.0", description = "Open issues" }
            nit.command("open", { title = "Open", keys = "g l", when = "review" }, function() end)
            nit.command("quick", function() end)
            nit.scanner("trivy", { title = "Trivy", program = "trivy", args = { "fs", "--format", "sarif" } })
            "#,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(
            s.commands,
            vec![
                Command {
                    id: "linear.open".into(),
                    title: "Open".into(),
                    keys: vec!["g l".into()],
                    when: When::Review,
                },
                Command {
                    id: "linear.quick".into(),
                    title: "Quick".into(),
                    keys: vec![],
                    when: When::Global,
                },
            ]
        );
        assert_eq!(s.scanners.len(), 1);
        assert_eq!(s.scanners[0].id, "linear.trivy");
        assert_eq!(s.scanners[0].name, "Trivy");
        assert_eq!(s.scanners[0].command, ["trivy", "fs", "--format", "sarif"]);
        assert!(s.problems.is_empty(), "{:?}", s.problems);
    }

    #[test]
    fn a_plugin_registers_checks_with_filters_and_bad_ones_are_left_out() {
        let s = spec(
            "todos",
            r#"
            local nit = require("nit")
            nit.plugin { name = "todos" }
            nit.check("todo", { title = "No TODOs", paths = "src/**", languages = { "rust" } }, function() end)
            nit.check("glob", { paths = { "[" } }, function() end)
            nit.check("field", { titel = "X" }, function() end)
            "#,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(
            s.checks,
            [Check {
                id: "todos.todo".into(),
                title: "No TODOs".into(),
                paths: vec!["src/**".into()],
                languages: vec!["rust".into()],
            }]
        );
        assert_eq!(s.problems.len(), 2, "{:?}", s.problems);
        assert!(
            s.problems[0].contains("nit.check(\"glob\") is left out")
                && s.problems[0].contains("isn't a glob"),
            "{:?}",
            s.problems
        );
        assert!(
            s.problems[1].contains("nit.check(\"field\") is left out")
                && s.problems[1].contains("has no titel"),
            "{:?}",
            s.problems
        );
    }

    #[test]
    fn a_plugin_registers_a_forge_with_its_contract() {
        let s = spec(
            "codeberg",
            r#"
            local nit = require("nit")
            nit.plugin { name = "codeberg" }
            nit.forge("codeberg", {
                title = "Codeberg",
                hosts = { "codeberg.org", "*.codeberg.org" },
                methods = { "resolve_thread", "pull_request", "viewed_marks" },
                events = { "comment", "approve" },
                viewed = "full",
            }, {
                resolve_thread = function() end,
                pull_request = function() end,
            })
            "#,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(
            s.forges,
            [Forge {
                id: "codeberg".into(),
                title: "Codeberg".into(),
                hosts: vec!["codeberg.org".into(), "*.codeberg.org".into()],
                methods: vec!["pull_request".into(), "resolve_thread".into()],
                events: vec!["comment".into(), "approve".into()],
                viewed: "full".into(),
                core: false,
            }]
        );
        assert_eq!(
            s.problems,
            ["forge codeberg: viewed_marks is in methods but has no callback, so nit doesn't call it"]
        );

        let bad = spec(
            "codeberg",
            r#"
            local nit = require("nit")
            nit.plugin { name = "codeberg" }
            nit.forge("codeberg", { hosts = {}, methods = { "pull_request" } })
            nit.forge("other", { hosts = { "a/b" }, methods = { "pull_request" } })
            nit.forge("third", { hosts = { "codeberg.org" }, methods = { "teleport" } })
            nit.forge("fourth", { hosts = { "codeberg.org" }, viewed = "partial" }, { pull_request = function() end })
            "#,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(bad.forges.len(), 0);
        assert_eq!(bad.problems.len(), 4, "{:?}", bad.problems);
        assert!(
            bad.problems[0].contains("it has no hosts"),
            "{:?}",
            bad.problems
        );
        assert!(
            bad.problems[1].contains("isn't a host name"),
            "{:?}",
            bad.problems
        );
        assert!(
            bad.problems[2].contains("isn't part of the forge contract"),
            "{:?}",
            bad.problems
        );
        assert!(
            bad.problems[3].contains("viewed = \"partial\""),
            "{:?}",
            bad.problems
        );
    }

    #[test]
    fn permissions_keep_the_ones_nit_knows_and_report_the_rest() {
        let s = spec(
            "runner",
            r#"
            local nit = require("nit")
            nit.plugin { name = "runner", permissions = { "process", "network" } }
            nit.command("run", function() end)
            "#,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(s.permissions, ["process"]);
        assert!(
            s.problems
                .iter()
                .any(|p| p.contains("permission \"network\" isn't supported")),
            "{:?}",
            s.problems
        );
    }

    #[test]
    fn a_registered_plugin_needs_meta_and_reports_bad_options() {
        let e = spec(
            "linear",
            r#"local nit = require("nit"); nit.command("open", function() end)"#,
        )
        .err();
        assert_eq!(
            e.as_deref(),
            Some("plugin.lua didn't call nit.plugin { ... }")
        );
        let s = spec(
            "linear",
            r#"
            local nit = require("nit")
            nit.plugin { name = "linear" }
            nit.command("open", { titel = "Open" }, function() end)
            "#,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(s.commands, vec![]);
        assert_eq!(s.problems.len(), 1);
        assert!(s.problems[0].contains("has no titel"), "{:?}", s.problems);
    }
}
