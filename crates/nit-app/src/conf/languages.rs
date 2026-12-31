//! What Settings → Languages writes into config.toml: a language's server, its linters,
//! and your own servers. Each is a list of keys to set ([`super::page::set_all`] writes them as
//! one change), the same keys you would write by hand.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use super::schema::dotted;
use super::settings::Config;

/// Keys to set, dotted, and their values; null removes one.
pub type Changes = Vec<(String, Value)>;

fn key(path: &[&str]) -> String {
    dotted(&path.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
}

/// A server of your own as the form has it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Entry {
    /// Its id in `[language-servers.<id>]`: what nit calls it.
    pub id: String,
    /// The program and its arguments.
    pub command: Vec<String>,
    /// Extension to LSP language id.
    pub extensions: BTreeMap<String, String>,
    /// JSON, or empty.
    pub initialization_options: String,
}

impl Entry {
    /// What is wrong with it as nit would read it, or the server. `was`: the id it had, when it
    /// is one of yours being changed.
    ///
    /// # Errors
    /// Why nit can't run it, in words for the form.
    pub fn check(&self, config: &Config, was: Option<&str>) -> Result<nit_lsp::Declared, String> {
        let id = self.id.trim();
        let options = self.options()?;
        let declared = nit_lsp::Declared::new(id, "", &self.command, &self.extensions, &options)
            .map_err(|why| match why.strip_prefix("needs ") {
                Some(rest) => format!("It needs {rest}"),
                None => why,
            })?;
        if Some(id) != was && config.language_servers.contains_key(id) {
            return Err(format!(
                "You have a server called \"{id}\": give this one another name"
            ));
        }
        Ok(declared)
    }

    fn options(&self) -> Result<Map<String, Value>, String> {
        let text = self.initialization_options.trim();
        if text.is_empty() {
            return Ok(Map::new());
        }
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(options)) => Ok(options),
            Ok(_) => Err("Initialization options must be a JSON object, like {\"a\": 1}".into()),
            Err(e) => Err(format!("Initialization options aren't JSON: {e}")),
        }
    }
}

/// `language`'s server: `server`, or nit's choice for `None`.
#[must_use]
pub fn choose(language: &str, server: Option<&str>) -> Changes {
    vec![(
        key(&["languages", language, "server"]),
        server.map_or(Value::Null, |s| json!(s)),
    )]
}

/// `language`'s server starts in every repository by default, or only where one turns it on.
#[must_use]
pub fn start_everywhere(language: &str, on: bool) -> Changes {
    vec![(
        key(&["languages", language, "on"]),
        if on { json!(true) } else { Value::Null },
    )]
}

/// Repository `repo`'s choice for `server`: on, off, or `None` for its language's default.
#[must_use]
pub fn for_repo(config: &Config, repo: &str, server: &str, on: Option<bool>) -> Changes {
    let entry = config.repo.get(repo);
    let now = |list: fn(&super::settings::Repo) -> &Vec<String>| {
        entry.map_or_else(Vec::new, |r| list(r).clone())
    };
    let (mut ons, mut offs) = (
        now(|r| &r.language_servers),
        now(|r| &r.language_servers_off),
    );
    ons.retain(|s| s != server);
    offs.retain(|s| s != server);
    match on {
        Some(true) => ons.push(server.to_owned()),
        Some(false) => offs.push(server.to_owned()),
        None => {}
    }
    vec![
        (key(&["repo", repo, "language-servers"]), list(&ons)),
        (key(&["repo", repo, "language-servers-off"]), list(&offs)),
    ]
}

/// Your server `linter` checks `language`'s files, or no longer does.
#[must_use]
pub fn lint(config: &Config, language: &str, linter: &str, on: bool) -> Changes {
    let mut linters = config
        .languages
        .get(language)
        .map_or_else(Vec::new, |l| l.linters.clone());
    linters.retain(|l| l != linter);
    if on {
        linters.push(linter.to_owned());
    }
    vec![(key(&["languages", language, "linters"]), list(&linters))]
}

fn list(ids: &[String]) -> Value {
    if ids.is_empty() {
        Value::Null
    } else {
        json!(ids)
    }
}

/// Your server as the form has it, written whole; renamed from `was`, everything that named it
/// names it by its new id.
///
/// # Errors
/// Why it can't be saved: [`Entry::check`].
pub fn save(config: &Config, entry: &Entry, was: Option<&str>) -> Result<Changes, String> {
    entry.check(config, was)?;
    let id = entry.id.trim();
    let options = entry.options()?;
    let mut changes = Changes::new();
    let at = |field: &str| key(&["language-servers", id, field]);
    if let Some(old) = was.filter(|w| *w != id) {
        changes.extend(renamed(config, old, Some(id)));
        if let Some(name) = config
            .language_servers
            .get(old)
            .map(|s| s.name.clone())
            .filter(|n| !n.is_empty())
        {
            changes.push((at("name"), json!(name)));
        }
    }
    changes.push((at("command"), json!(entry.command)));
    changes.push((at("extensions"), json!(entry.extensions)));
    let options = if options.is_empty() {
        Value::Null
    } else {
        Value::Object(options)
    };
    changes.push((at("initialization-options"), options));
    Ok(changes)
}

/// Your server `id` gone, and every place that named it.
#[must_use]
pub fn remove(config: &Config, id: &str) -> Changes {
    renamed(config, id, None)
}

/// `old` gone from `[language-servers]`, and every language and repository that named it naming
/// `new` instead, or nothing.
fn renamed(config: &Config, old: &str, new: Option<&str>) -> Changes {
    let mut changes = vec![(key(&["language-servers", old]), Value::Null)];
    let swap = |ids: &[String]| -> Vec<String> {
        let mut out = Vec::new();
        for id in ids {
            let id = if id == old { new } else { Some(id.as_str()) };
            if let Some(id) = id.filter(|i| !out.iter().any(|o: &String| o == i)) {
                out.push(id.to_owned());
            }
        }
        out
    };
    for (language, chosen) in &config.languages {
        if chosen.server == old {
            changes.push((
                key(&["languages", language, "server"]),
                new.map_or(Value::Null, |n| json!(n)),
            ));
        }
        if chosen.linters.iter().any(|l| l == old) {
            changes.push((
                key(&["languages", language, "linters"]),
                list(&swap(&chosen.linters)),
            ));
        }
    }
    for (repo, settings) in &config.repo {
        let lists = [
            ("language-servers", &settings.language_servers),
            ("language-servers-off", &settings.language_servers_off),
        ];
        for (field, ids) in lists {
            if ids.iter().any(|l| l == old) {
                changes.push((key(&["repo", repo, field]), list(&swap(ids))));
            }
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conf::file::{read, ConfigFile, Loaded};
    use crate::conf::page::set_all;
    use crate::store::Store;

    fn write(f: &ConfigFile, st: &Store, changes: &Changes) {
        let pairs: Vec<(&str, Value)> = changes
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        set_all(f, st, &pairs).unwrap();
    }

    fn setup(text: &str) -> (tempfile::TempDir, Store, ConfigFile) {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::at(&dir.path().join("nit.db"), "p:a").unwrap();
        let f = ConfigFile::at(dir.path().join("config.toml"));
        std::fs::write(f.path(), text).unwrap();
        (dir, st, f)
    }

    fn entry(id: &str, command: &[&str], extensions: &[(&str, &str)]) -> Entry {
        Entry {
            id: id.into(),
            command: command.iter().map(|c| (*c).to_owned()).collect(),
            extensions: extensions
                .iter()
                .map(|(e, l)| ((*e).to_owned(), (*l).to_owned()))
                .collect(),
            initialization_options: String::new(),
        }
    }

    #[test]
    fn a_choice_is_saved_read_and_put_back_with_your_comments_kept() {
        let mine = "# my settings\n[diff]\nlayout = \"unified\" # always\n";
        let (_dir, st, f) = setup(mine);
        write(&f, &st, &choose("typescript", Some("tsrs")));
        let text = std::fs::read_to_string(f.path()).unwrap();
        assert!(text.starts_with(mine), "{text}");
        assert!(
            text.contains("[languages.typescript]\nserver = \"tsrs\""),
            "{text}"
        );
        assert_eq!(f.get().config.languages["typescript"].server, "tsrs");
        assert!(f.get().problems.is_empty(), "{:?}", f.get().problems);

        write(&f, &st, &choose("typescript", None));
        assert_eq!(std::fs::read_to_string(f.path()).unwrap(), mine);
        assert!(f.get().config.languages.is_empty());
    }

    #[test]
    fn a_choice_you_wrote_by_hand_is_the_one_settings_shows_and_changes() {
        let hand = "[languages.typescript] # mine\nserver = \"tsrs\" # fast\n";
        let (_dir, st, f) = setup(hand);
        assert_eq!(f.get().config.languages["typescript"].server, "tsrs");
        write(
            &f,
            &st,
            &choose("typescript", Some("typescript-language-server")),
        );
        assert_eq!(
            std::fs::read_to_string(f.path()).unwrap(),
            "[languages.typescript] # mine\nserver = \"typescript-language-server\" # fast\n"
        );
    }

    #[test]
    fn a_default_starts_a_server_everywhere_and_a_repository_turns_it_on_off_or_back() {
        let mine = "[diff]\nlayout = \"unified\"\n";
        let (_dir, st, f) = setup(mine);
        write(&f, &st, &start_everywhere("rust", true));
        let now = f.get();
        assert!(now.problems.is_empty(), "{:?}", now.problems);
        assert_eq!(now.config.default_servers(), ["rust"]);
        assert_eq!(now.config.repo_server("x", "rust"), None);

        write(&f, &st, &for_repo(&now.config, "x", "rust", Some(false)));
        let now = f.get();
        assert_eq!(now.config.repo_server("x", "rust"), Some(false));
        assert_eq!(now.config.repo["x"].language_servers, Vec::<String>::new());

        // On moves it from one list to the other; the default puts it in neither.
        write(&f, &st, &for_repo(&now.config, "x", "rust", Some(true)));
        let now = f.get();
        assert_eq!(now.config.repo_server("x", "rust"), Some(true));
        assert_eq!(
            now.config.repo["x"].language_servers_off,
            Vec::<String>::new()
        );
        write(&f, &st, &for_repo(&now.config, "x", "rust", None));
        write(&f, &st, &start_everywhere("rust", false));
        assert_eq!(std::fs::read_to_string(f.path()).unwrap(), mine);
    }

    #[test]
    fn a_default_runs_as_the_server_chosen_for_its_language() {
        let (_dir, st, f) = setup("");
        let tsgo = entry("tsgo", &["tsgo", "--lsp"], &[("ts", "typescript")]);
        write(&f, &st, &save(&f.get().config, &tsgo, None).unwrap());
        write(&f, &st, &choose("typescript", Some("tsgo")));
        write(&f, &st, &start_everywhere("typescript", true));
        write(&f, &st, &choose("go", Some("gopls")));
        write(&f, &st, &start_everywhere("go", true));
        let now = f.get();
        assert!(now.problems.is_empty(), "{:?}", now.problems);
        // One of nit's runs as its language; one of yours as itself.
        assert_eq!(now.config.default_servers(), ["go", "tsgo"]);
    }

    #[test]
    fn a_server_renamed_or_removed_leaves_the_repositories_that_turned_it_off() {
        let (_dir, st, f) = setup("");
        let oxc = entry("oxc", &["oxc_language_server"], &[("ts", "typescript")]);
        write(&f, &st, &save(&f.get().config, &oxc, None).unwrap());
        write(&f, &st, &for_repo(&f.get().config, "x", "oxc", Some(false)));
        let mut renamed = oxc.clone();
        renamed.id = "oxlint".into();
        write(
            &f,
            &st,
            &save(&f.get().config, &renamed, Some("oxc")).unwrap(),
        );
        assert_eq!(f.get().config.repo["x"].language_servers_off, ["oxlint"]);
        write(&f, &st, &remove(&f.get().config, "oxlint"));
        assert!(f
            .get()
            .config
            .repo
            .get("x")
            .is_none_or(|r| r.language_servers_off.is_empty()));
        assert!(f.get().problems.is_empty(), "{:?}", f.get().problems);
    }

    #[test]
    fn your_server_is_written_whole_then_changed_renamed_and_removed_everywhere() {
        let (_dir, st, f) = setup("[repo.x]\nlanguage-servers = [\"typescript\"]\n");
        let mut oxc = entry(
            "oxc",
            &["oxc_language_server"],
            &[("ts", "typescript"), ("tsx", "typescriptreact")],
        );
        oxc.initialization_options = r#"{"run": "onType"}"#.into();
        write(&f, &st, &save(&f.get().config, &oxc, None).unwrap());
        write(&f, &st, &lint(&f.get().config, "typescript", "oxc", true));
        write(
            &f,
            &st,
            &[(
                "repo.x.language-servers".to_owned(),
                json!(["typescript", "oxc"]),
            )]
            .into(),
        );
        let now = f.get();
        assert!(now.problems.is_empty(), "{:?}", now.problems);
        assert_eq!(now.config.declared_servers().len(), 1);
        let server = &now.config.language_servers["oxc"];
        assert_eq!(server.extensions["tsx"], "typescriptreact");
        assert_eq!(server.initialization_options["run"], "onType");
        assert_eq!(now.config.languages["typescript"].linters, ["oxc"]);

        oxc.id = "oxlint".into();
        oxc.initialization_options = String::new();
        write(&f, &st, &save(&now.config, &oxc, Some("oxc")).unwrap());
        let now = f.get();
        assert!(now.problems.is_empty(), "{:?}", now.problems);
        assert!(!now.config.language_servers.contains_key("oxc"));
        assert!(now.config.language_servers["oxlint"]
            .initialization_options
            .is_empty());
        assert_eq!(now.config.languages["typescript"].linters, ["oxlint"]);
        assert_eq!(
            now.config.repo["x"].language_servers,
            ["typescript", "oxlint"]
        );

        write(&f, &st, &remove(&now.config, "oxlint"));
        assert_eq!(
            std::fs::read_to_string(f.path()).unwrap(),
            "[repo.x]\nlanguage-servers = [\"typescript\"]\n"
        );
    }

    #[test]
    fn the_form_hears_why_nit_cant_run_a_server() {
        let config: Config = read(
            "[language-servers.nix]\ncommand = [\"nixd\"]\nextensions = { nix = \"nix\" }\n",
            &Loaded::default(),
        )
        .config;
        let why = |e: Entry| e.check(&config, None).unwrap_err();
        let ts = [("ts", "typescript")];
        assert_eq!(
            why(entry("tsgo", &[], &ts)),
            "It needs a command, like [\"nixd\"]"
        );
        assert!(why(entry("tsgo", &["./tsgo"], &ts)).contains("relative path"));
        assert!(
            why(entry("tsgo", &["tsgo"], &[(".ts", "typescript")])).contains("isn't an extension")
        );
        assert!(why(entry("tsrs", &["tsgo"], &ts)).contains("nit has its own"));
        assert!(why(entry("nix", &["tsgo"], &ts)).contains("You have a server called"));
        let mut bad = entry("tsgo", &["tsgo"], &ts);
        bad.initialization_options = "{".into();
        assert!(why(bad).contains("aren't JSON"));
        assert!(entry("nix", &["nil"], &ts)
            .check(&config, Some("nix"))
            .is_ok());
        assert!(entry("tsgo", &["/opt/tsgo"], &ts)
            .check(&config, None)
            .is_ok());
    }

    #[test]
    fn a_choice_or_linter_nit_cant_find_is_a_problem_by_its_key() {
        let text = "[languages.typescript]\nserver = \"gopls\"\nlinters = [\"nope\"]\n\n[languages.cobol]\nserver = \"x\"\n";
        let read = read(text, &Loaded::default());
        let keys: Vec<&str> = read.problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "languages.cobol",
                "languages.typescript.server",
                "languages.typescript.linters"
            ],
            "{:?}",
            read.problems
        );
    }
}
