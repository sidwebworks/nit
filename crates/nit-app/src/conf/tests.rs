use std::path::Path;

use serde_json::{json, Value};

use super::file::{read, ConfigFile, Loaded};
use super::migrate;
use super::page::{
    entries, prefs, prefs_for, prefs_over, prefs_patch, set_all, theme, Source, ValueType, PREFS,
};
use super::schema::{dotted, extra, fixed_leaves, is_key, schema, schema_at, undotted, ACTIONS};
use super::settings::{AccountAgent, Config, Inline, Layout, Mode, RepoScope, Reviewer, SignIn};
use crate::store::Store;
use crate::types::{Auth, KeyProvider};

fn store(dir: &Path) -> Store {
    Store::at(&dir.join("nit.db"), "p:a").unwrap()
}

fn file(dir: &Path) -> ConfigFile {
    ConfigFile::at(dir.join("config.toml"))
}

fn text(f: &ConfigFile) -> String {
    std::fs::read_to_string(f.path()).unwrap_or_default()
}

#[test]
fn every_setting_has_a_description_and_a_kind_the_page_can_show() {
    let mut paths = Vec::new();
    fixed_leaves(schema(), &mut Vec::new(), &mut paths);
    assert!(paths.len() > 20, "{paths:?}");
    let mut with_keys = Loaded::default();
    with_keys
        .config
        .keys
        .insert("next-file".into(), vec!["h".into()]);
    for path in &paths {
        let node = schema_at(schema(), path).unwrap();
        assert!(ValueType::of(node).is_some(), "{path:?}: {node}");
    }
    for e in entries(&with_keys, Some("github.com/a/b")) {
        let key = e.key.as_str();
        assert!(
            !e.doc.is_empty() && !e.doc.contains('\n'),
            "{key} has no one-line description"
        );
        if key != "keys.next-file" {
            assert!(!e.changed, "{key}");
            assert_eq!(e.from, Source::Default);
        }
    }
}

/// GET /api/config's entry for a setting, as the page reads it.
#[test]
fn a_setting_is_listed_with_its_bounds_and_where_its_value_is_from() {
    let mut loaded = Loaded::default();
    loaded.config.github.poll_seconds = 90;
    loaded.present.insert("github.poll-seconds".into());
    let listed = entries(&loaded, None);
    let poll = listed
        .iter()
        .find(|e| e.key == "github.poll-seconds")
        .unwrap();
    let mut json = serde_json::to_value(poll).unwrap();
    json["doc"] = json!("");
    assert_eq!(
        json,
        json!({
            "key": "github.poll-seconds", "group": "github", "type": "integer", "minimum": 0, "maximum": 600,
            "default": 30, "doc": "", "value": 90, "changed": true, "from": "user",
        })
    );
    let inline = listed
        .iter()
        .find(|e| e.key == "diff.inline-changes")
        .unwrap();
    assert_eq!(inline.value_type, ValueType::Enum);
    assert!(inline.values.as_ref().is_some_and(|v| !v.is_empty()));
}

#[test]
fn a_repo_key_that_is_meant_to_be_a_folder_but_isnt_is_reported() {
    let missing = r#"[repo."~/does-not-exist-anywhere"]
ai = { reviewer = "claude" }
"#;
    let loaded = read(missing, &Loaded::default());
    assert!(
        loaded
            .problems
            .iter()
            .any(|p| p.key.contains("does-not-exist-anywhere")
                && p.message.contains("isn't a folder")),
        "{:?}",
        loaded.problems
    );
    // A key that isn't a folder path (an organization or origin) isn't checked.
    let org = r#"[repo."github.com/acme"]
ai = { reviewer = "claude" }
"#;
    let loaded = read(org, &Loaded::default());
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
}

#[test]
fn the_defaults_round_trip_through_toml() {
    let c = Config::default();
    let text = toml::to_string(&c).unwrap();
    let back = read(&text, &Loaded::default());
    assert_eq!(back.config, c);
    assert!(back.problems.is_empty(), "{:?}", back.problems);
}

#[test]
fn keys_are_dotted_and_quoted_as_toml_writes_them() {
    let path = vec![
        "repo".to_owned(),
        "github.com/a/b".to_owned(),
        "language-servers".to_owned(),
    ];
    assert_eq!(dotted(&path), r#"repo."github.com/a/b".language-servers"#);
    assert_eq!(undotted(&dotted(&path)), Some(path));
    assert_eq!(undotted("diff.hide.tests").unwrap().len(), 3);
    assert_eq!(undotted("diff..tests"), None);
    assert_eq!(undotted("diff."), None);
}

#[test]
fn a_wrong_value_keeps_the_last_good_one_and_says_where() {
    let good = read("[diff.hide]\ntests = true\n", &Loaded::default());
    assert!(good.config.diff.hide.tests);
    let text = "[appearance]\ncode-size = 14\n\n[diff.hide]\ntests = \"maybe\"\n\n[nope]\nx = 1\n";
    let bad = read(text, &good);
    assert!(bad.config.diff.hide.tests, "the last good value stands");
    assert!(
        (bad.config.appearance.code_size - 14.0).abs() < f64::EPSILON,
        "the rest apply"
    );
    let p = bad
        .problems
        .iter()
        .find(|p| p.key == "diff.hide.tests")
        .unwrap();
    assert_eq!(p.line, Some(5));
    assert!(
        bad.problems.iter().any(|p| p.key == "nope"),
        "{:?}",
        bad.problems
    );
    let out_of_range = read("[appearance]\ncode-size = 40\n", &good);
    assert!((out_of_range.config.appearance.code_size - 12.5).abs() < f64::EPSILON);
    assert_eq!(out_of_range.problems[0].key, "appearance.code-size");
    // A file that doesn't parse changes nothing.
    let broken = read("[diff\n", &good);
    assert!(broken.broken);
    assert_eq!(broken.config, good.config);
    assert_eq!(broken.problems[0].line, Some(1));
}

#[test]
fn keys_and_language_servers_are_checked() {
    let ok = read(
        "[keys]\nnext-file = [\"h\"]\nsearch = [\"Mod+j\", \"g d\", \"Mod+Shift+F\"]\n\n[repo.\"github.com/a/b\"]\nlanguage-servers = [\"rust\"]\n",
        &Loaded::default(),
    );
    assert!(ok.problems.is_empty(), "{:?}", ok.problems);
    assert_eq!(ok.config.keys["search"].len(), 3);
    assert_eq!(ok.config.repo["github.com/a/b"].language_servers, ["rust"]);
    let bad = read(
        "[keys]\nno-such-action = [\"h\"]\nsearch = [\"Hyper+j\"]\n\n[repo.x]\nlanguage-servers = [\"cobol\", \"rust\"]\nlanguage-servers-off = [\"fortran\"]\n",
        &Loaded::default(),
    );
    let keys: Vec<&str> = bad.problems.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "keys.no-such-action",
            "keys.search",
            "repo.x.language-servers",
            "repo.x.language-servers-off"
        ]
    );
    assert!(bad.config.keys.is_empty());
    let said = &bad.problems[2].message;
    assert!(said.starts_with("no language server \"cobol\""), "{said}");
    // The ones nit knows stay on.
    assert_eq!(bad.config.repo["x"].language_servers, ["cobol", "rust"]);
}

#[test]
fn a_server_you_declare_can_be_turned_on_and_half_of_one_says_what_is_missing() {
    let text = "[repo.\"github.com/a/b\"]\nlanguage-servers = [\"nix\", \"rust\"]\n\n[language-servers.nix]\ncommand = [\"nixd\"]\nextensions = { nix = \"nix\" }\n\n[language-servers.nix.initialization-options]\nnested = { on = true }\n";
    let ok = read(text, &Loaded::default());
    assert!(ok.problems.is_empty(), "{:?}", ok.problems);
    assert_eq!(
        ok.config.repo["github.com/a/b"].language_servers,
        ["nix", "rust"]
    );
    let yours = ok.config.declared_servers();
    assert_eq!(
        yours.iter().map(nit_lsp::Declared::id).collect::<Vec<_>>(),
        ["nix"]
    );
    assert_eq!(
        ok.config.language_servers["nix"].initialization_options["nested"]["on"],
        true
    );
    let back = read(&toml::to_string(&ok.config).unwrap(), &Loaded::default());
    assert_eq!(back.config, ok.config);

    let half = read(
        "[language-servers.nix]\ncommand = [\"nixd\"]\n\n[repo.x]\nlanguage-servers = [\"nix\"]\n",
        &Loaded::default(),
    );
    assert_eq!(half.config.declared_servers(), []);
    let keys: Vec<&str> = half.problems.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["language-servers.nix", "repo.x.language-servers"]);
    assert_eq!(half.problems[0].line, Some(1));
    assert!(half.problems[0].message.contains("needs the extensions"));
}

#[test]
fn turning_a_declared_server_on_keeps_its_table() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    let mine =
        "[language-servers.nix] # mine\ncommand = [\"nixd\"]\nextensions = { nix = \"nix\" }\n";
    std::fs::write(f.path(), mine).unwrap();
    let key = "repo.\"github.com/a/b\".language-servers";
    f.set(&st, key, &json!(["nix"])).unwrap();
    assert!(text(&f).contains(mine), "{}", text(&f));
    assert_eq!(
        f.get().config.repo["github.com/a/b"].language_servers,
        ["nix"]
    );
}

#[test]
fn turning_a_server_on_beside_one_with_a_mistake_keeps_both() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    let text =
        "[language-servers.nix]\ncommand = [\"nixd\"]\n\n[repo.x]\nlanguage-servers = [\"nix\"]\n";
    std::fs::write(f.path(), text).unwrap();
    f.set(&st, "repo.x.language-servers", &json!(["nix", "rust"]))
        .unwrap();
    // As after a restart: nothing was read before.
    let again = ConfigFile::at(f.path().to_owned()).get();
    assert_eq!(again.config.repo["x"].language_servers, ["nix", "rust"]);
    assert_eq!(again.problems.len(), 2, "{:?}", again.problems);
}

#[test]
fn nit_writes_only_what_differs_and_keeps_your_comments() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    std::fs::write(
        f.path(),
        "# mine\n[commands]\neditor = \"zed {file}:{line}\" # my editor\n",
    )
    .unwrap();
    f.set(&st, "diff.hide.tests", &json!(true)).unwrap();
    f.set(&st, "appearance.code-size", &json!(14)).unwrap();
    let t = text(&f);
    assert!(t.starts_with("# mine\n"), "{t}");
    assert!(t.contains("# my editor"), "{t}");
    assert!(t.contains("[diff.hide]\ntests = true"), "{t}");
    assert!(!t.contains("[diff]\n"), "no empty parent header: {t}");
    assert!(f.get().config.diff.hide.tests);
    assert!(dir.path().join("config.schema.json").exists());
    // Back to the default: a key nit wrote goes, and so does the table it leaves empty.
    f.set(&st, "diff.hide.tests", &json!(false)).unwrap();
    assert!(!text(&f).contains("tests"), "{}", text(&f));
    assert!(!text(&f).contains("[diff"), "{}", text(&f));
    // One you wrote stays, at the default.
    std::fs::write(f.path(), "[ai]\nnits = false # I like it quiet\n").unwrap();
    f.set(&st, "ai.nits", &json!(true)).unwrap();
    assert!(
        text(&f).contains("nits = true # I like it quiet"),
        "{}",
        text(&f)
    );
    // Wrong values and keys are refused, and the file is untouched.
    let before = text(&f);
    assert!(f.set(&st, "ai.reviewer", &json!("gpt")).is_err());
    assert!(f.set(&st, "ai.nit.url", &json!("localhost:11434")).is_err());
    assert!(f.set(&st, "ai.nope", &json!(true)).is_err());
    assert!(
        f.set(&st, "diff.hide", &json!(true)).is_err(),
        "a table isn't a value"
    );
    assert_eq!(text(&f), before);
    // A file that doesn't parse isn't written over.
    std::fs::write(f.path(), "[ai\n").unwrap();
    let e = f.set(&st, "ai.nits", &json!(false)).unwrap_err();
    assert!(e.contains("line 1 first"), "{e}");
    assert_eq!(text(&f), "[ai\n");
}

#[test]
fn a_new_file_gets_the_header_and_a_map_entry_can_be_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    f.set(&st, "keys.next-file", &json!(["h"])).unwrap();
    let t = text(&f);
    assert!(t.starts_with("#:schema ./config.schema.json\n"), "{t}");
    assert_eq!(f.get().config.keys["next-file"], ["h"]);
    f.set(&st, "keys.next-file", &Value::Null).unwrap();
    assert!(f.get().config.keys.is_empty());
    assert!(!text(&f).contains("next-file"));
}

#[test]
fn the_pages_prefs_are_a_view_of_the_config() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    let patch = json!({"inlineChanges": "word", "minimap": false, "stickyScroll": false, "auth": "apiKey", "codexModel": "  gpt-5  ", "pollSeconds": 0, "syncViewed": false, "unknown": 1});
    set_all(&f, &st, &prefs_patch(&patch)).unwrap();
    let c = f.get().config.clone();
    assert_eq!(c.diff.inline_changes, Inline::Words);
    assert!(!c.diff.minimap && !c.diff.sticky_scroll);
    assert_eq!(c.ai.claude.sign_in, SignIn::ApiKey);
    assert_eq!(c.ai.codex.model, "gpt-5");
    assert_eq!(c.github.poll_seconds, 0);
    assert!(!c.github.sync_viewed);
    let p = prefs(&c);
    assert_eq!(p.inline_changes, "word");
    assert!(!p.minimap && !p.sticky_scroll);
    assert_eq!(p.auth, Auth::ApiKey);
    assert_eq!(p.codex_model, "gpt-5");
    assert_eq!(prefs(&Config::default()), crate::types::Prefs::default());
    let t = theme(json!({"mode": "dark", "vars": {"a": 1}}), &c);
    assert_eq!(t["mode"], "system", "the config wins");
    assert_eq!(t["vars"]["a"], 1, "the colours stay");
}

fn scope(origin: Option<&str>, main: &Path) -> RepoScope {
    RepoScope {
        origin: origin.map(str::to_owned),
        main: main.to_owned(),
        pick: None,
    }
}

#[test]
fn a_repo_ai_prefers_exact_origin_then_deepest_folder_then_organization() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let work = root.join("work");
    let acme = work.join("acme");
    let shop = acme.join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    let text = format!(
        "[ai]\nreviewer = \"nit\"\n\n[repo.\"github.com/acme\".ai]\nreviewer = \"codex\"\n\n[repo.\"github.com/acme/shop\".ai]\nreviewer = \"claude\"\n\n[repo.\"{}\".ai]\nreviewer = \"acp\"\n\n[repo.\"{}\".ai]\nreviewer = \"nit\"\n",
        work.display(),
        acme.display(),
    );
    let loaded = read(&text, &Loaded::default());
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let config = loaded.config;
    assert_eq!(config.ai.reviewer, Reviewer::Nit);
    let reviewer = |origin, path| {
        config
            .ai_for(&scope(origin, path))
            .and_then(|ai| ai.reviewer)
    };
    // Exact origin beats the matching folders and organization.
    assert_eq!(
        reviewer(Some("github.com/acme/shop"), &shop),
        Some(Reviewer::Claude)
    );
    // The deepest folder beats a shallower one and the organization.
    assert_eq!(
        reviewer(Some("github.com/acme/other"), &shop),
        Some(Reviewer::Nit)
    );
    assert_eq!(
        reviewer(Some("github.com/acme/other"), &acme),
        Some(Reviewer::Nit)
    );
    // A folder beats the organization, and matches without an origin too.
    assert_eq!(
        reviewer(Some("github.com/acme/other"), &work),
        Some(Reviewer::Acp)
    );
    assert_eq!(reviewer(None, &work), Some(Reviewer::Acp));
    // Only the organization matches the main checkout.
    let outside = tempfile::tempdir().unwrap();
    assert_eq!(
        reviewer(Some("github.com/acme/other"), outside.path()),
        Some(Reviewer::Codex)
    );
    // No key matches.
    assert_eq!(
        reviewer(Some("github.com/other/repo"), outside.path()),
        None
    );
}

#[test]
fn a_linked_worktree_outside_the_folder_follows_its_main_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let work = root.join("work");
    let main = work.join("acme/shop");
    std::fs::create_dir_all(&main).unwrap();
    let text = format!(
        "[repo.\"{}\"]\nlanguage-servers = [\"rust\"]\n\n[repo.\"{}\".ai]\nreviewer = \"claude\"\n",
        work.display(),
        work.display(),
    );
    let loaded = read(&text, &Loaded::default());
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    // The review's checkout is a linked worktree elsewhere; the scope carries the main checkout.
    let linked = root.join("review-wt");
    std::fs::create_dir_all(&linked).unwrap();
    assert_eq!(
        loaded
            .config
            .ai_for(&scope(None, &main))
            .and_then(|ai| ai.reviewer),
        Some(Reviewer::Claude)
    );
    assert_eq!(
        loaded
            .config
            .ai_for(&scope(None, &linked))
            .and_then(|ai| ai.reviewer),
        None
    );
}

#[test]
fn a_repo_ai_override_sets_prefs_reviewer() {
    let loaded = read(
        "[ai]\nreviewer = \"auto\"\n\n[repo.\"github.com/acme\".ai]\nreviewer = \"claude\"\n\n[repo.\"github.com/elsewhere\"]\nlanguage-servers = [\"rust\"]\n",
        &Loaded::default(),
    );
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let config = loaded.config;
    let acme = scope(Some("github.com/acme/shop"), Path::new("/nowhere"));
    assert_eq!(prefs_for(&config, Some(&acme)).reviewer, Reviewer::Claude);
    assert_eq!(prefs_for(&config, None).reviewer, Reviewer::Auto);
    let other = scope(Some("github.com/other/shop"), Path::new("/nowhere"));
    assert_eq!(prefs_for(&config, Some(&other)).reviewer, Reviewer::Auto);
}

/// Every field of a `[repo."…".ai]` override is laid over the global `[ai]`, and an empty `ai`
/// table for one repository blocks nothing for the next.
#[test]
fn a_repo_ai_override_overlays_every_choice_and_an_empty_one_is_ignored() {
    let loaded = read(
        "[ai]\nreviewer = \"auto\"\n[ai.claude]\nmodel = \"sonnet\"\neffort = \"medium\"\n[ai.nit]\nprovider = \"anthropic\"\nmodel = \"opus\"\nurl = \"\"\n[ai.codex]\nsign-in = \"account\"\nmodel = \"gpt-4o\"\neffort = \"medium\"\n[ai.acp]\nagent = \"opencode\"\n\n[repo.\"github.com/acme\"]\nlanguage-servers = [\"rust\"]\n[repo.\"github.com/acme\".ai]\nreviewer = \"claude\"\n[repo.\"github.com/acme\".ai.claude]\nsign-in = \"api-key\"\nmodel = \"opus\"\neffort = \"high\"\n[repo.\"github.com/acme\".ai.nit]\nprovider = \"openai\"\nmodel = \"gpt-4o\"\nurl = \"http://localhost:11434/v1\"\neffort = \"low\"\n[repo.\"github.com/acme\".ai.codex]\nsign-in = \"api-key\"\nmodel = \"gpt-5\"\neffort = \"high\"\n[repo.\"github.com/acme\".ai.acp]\nagent = \"antigravity-acp\"\ncommand = \"my-agent --acp\"\nmodel = \"deep\"\neffort = \"high\"\n\n[repo.\"github.com/other\".ai]\n",
        &Loaded::default(),
    );
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let config = loaded.config;

    let acme = scope(Some("github.com/acme/shop"), Path::new("/nowhere"));
    let p = prefs_for(&config, Some(&acme));
    assert_eq!(p.reviewer, Reviewer::Claude);
    assert_eq!(p.auth, Auth::ApiKey);
    assert_eq!(p.model, "opus");
    assert_eq!(p.effort, "high");
    assert_eq!(p.nit_provider, Some(KeyProvider::Openai));
    assert_eq!(p.nit_model, "gpt-4o");
    assert_eq!(p.nit_url, "http://localhost:11434/v1");
    assert_eq!(p.nit_effort, "low");
    assert_eq!(p.codex_auth, Auth::ApiKey);
    assert_eq!(p.codex_model, "gpt-5");
    assert_eq!(p.codex_effort, "high");
    assert_eq!(p.acp_agent, "antigravity-acp");
    assert_eq!(p.acp_command, "my-agent --acp");
    assert_eq!(p.acp_model, "deep");
    assert_eq!(p.acp_effort, "high");

    // An empty `ai` table for the organization matches nothing, so the global `auto` stands.
    let other = scope(Some("github.com/other/shop"), Path::new("/nowhere"));
    assert_eq!(config.ai_for(&other), None);
    assert_eq!(prefs_for(&config, Some(&other)).reviewer, Reviewer::Auto);
}

/// A value the page can't take falls back to its default alone: the other settings keep theirs.
#[test]
fn a_pref_that_cant_be_read_falls_back_alone() {
    let file = json!({
        "appearance": {"wrap": true, "code-size": 15.0},
        "diff": {"minimap": "yes"},
        "github": {"poll-seconds": 5},
    });
    let p = prefs_over(crate::types::Prefs::default(), &file);
    assert!(p.wrap);
    assert!((p.font_size - 15.0).abs() < f64::EPSILON);
    assert_eq!(p.poll_seconds, 5);
    assert_eq!(p.minimap, crate::types::Prefs::default().minimap);
}

/// The AI choices a config.toml holds today read as the page's typed prefs, go out on the wire
/// in the words the page has always had, and are saved back as the same values.
#[test]
fn the_ai_choices_saved_today_keep_their_words_on_the_wire_and_in_the_file() {
    let saved = [
        ("auto", "auto", "account", "account"),
        ("nit", "openai", "api-key", "account"),
        ("claude", "anthropic", "account", "api-key"),
        ("codex", "compatible", "api-key", "api-key"),
        ("acp", "auto", "account", "account"),
    ];
    for (reviewer, provider, claude, codex) in saved {
        let toml = format!(
            "[ai]\nreviewer = \"{reviewer}\"\n[ai.nit]\nprovider = \"{provider}\"\n[ai.claude]\nsign-in = \"{claude}\"\n[ai.codex]\nsign-in = \"{codex}\"\n"
        );
        let loaded = read(&toml, &Loaded::default());
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        let p = prefs(&loaded.config);
        assert_eq!(p.auth == Auth::ApiKey, claude == "api-key", "{toml}");
        assert_eq!(p.nit_provider.is_none(), provider == "auto", "{toml}");
        let page = |file: &str| if file == "api-key" { "apiKey" } else { "login" };
        let wire = serde_json::to_value(&p).unwrap();
        assert_eq!(wire["reviewer"], reviewer);
        assert_eq!(wire["nitProvider"], provider);
        assert_eq!(wire["auth"], page(claude));
        assert_eq!(wire["codexAuth"], page(codex));

        let dir = tempfile::tempdir().unwrap();
        let (st, f) = (store(dir.path()), file(dir.path()));
        set_all(&f, &st, &prefs_patch(&wire)).unwrap();
        assert_eq!(
            f.get().config,
            loaded.config,
            "{toml} came back as\n{}",
            text(&f)
        );
    }
}

#[test]
fn the_databases_settings_move_into_the_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    st.set_setting(
        "prefs",
        &json!({"wrap": true, "fontSize": 12.5, "model": "opus"}),
    )
    .unwrap();
    st.set_setting(
        "theme",
        &json!({"mode": "dark", "lightThemeName": "zinc-light", "vars": {}}),
    )
    .unwrap();
    st.set_setting("layout", &json!({"style": "unified", "sidebar": false}))
        .unwrap();
    st.set_setting("intel:abc", &json!(["rust"])).unwrap();
    std::fs::write(f.path(), "[appearance]\nwrap = false\n").unwrap();
    migrate::once(&f, &st);
    migrate::repo(&f, &st, "intel:abc", "github.com/a/b");
    let c = f.get().config.clone();
    assert!(!c.appearance.wrap, "what the file says wins");
    assert_eq!(c.ai.claude.model, "opus");
    assert_eq!(c.appearance.theme, Mode::Dark);
    assert_eq!(c.diff.layout, Layout::Unified);
    assert_eq!(c.repo["github.com/a/b"].language_servers, ["rust"]);
    let t = text(&f);
    assert!(
        !t.contains("code-size") && !t.contains("light-theme"),
        "defaults aren't written: {t}"
    );
    // Once: a later change in the database isn't moved again.
    st.set_setting("prefs", &json!({"model": "haiku"})).unwrap();
    migrate::once(&f, &st);
    assert_eq!(f.get().config.ai.claude.model, "opus");
}

#[test]
fn notation() {
    for k in [
        "c",
        "C",
        "Mod+j",
        "g d",
        "Esc",
        "Mod+Shift+F",
        "?",
        "Mod++",
        "/",
    ] {
        assert!(is_key(k), "{k}");
    }
    for k in ["", "Hyper+j", "Mod+", "abc", "g  d"] {
        assert!(!is_key(k), "{k}");
    }
    assert!(ACTIONS.contains("next-file") && ACTIONS.len() > 20);
}

#[test]
fn saving_the_whole_prefs_object_writes_only_what_changed() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    // The page sends every field; at their defaults, nothing is written.
    let all = serde_json::to_value(crate::types::Prefs::default()).unwrap();
    set_all(&f, &st, &prefs_patch(&all)).unwrap();
    assert_eq!(text(&f), "", "nothing at its default is written");
    // One changed field among the rest: one key.
    let mut one = all.clone();
    one["wrap"] = json!(true);
    set_all(&f, &st, &prefs_patch(&one)).unwrap();
    assert!(
        f.get().present.len() == 1 && f.get().present.contains("appearance.wrap"),
        "{}",
        text(&f)
    );
    // Back to the default: the key nit wrote goes.
    set_all(&f, &st, &prefs_patch(&all)).unwrap();
    assert!(f.get().present.is_empty(), "{}", text(&f));
}

/// A field `PREFS` doesn't list would never be saved: `prefs_patch` drops what it doesn't know.
#[test]
fn every_pref_is_saved_under_a_config_key() {
    let all = serde_json::to_value(crate::types::Prefs::default()).unwrap();
    let mut fields: Vec<&str> = all
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut keyed: Vec<&str> = PREFS.iter().map(|(field, _)| *field).collect();
    fields.sort_unstable();
    keyed.sort_unstable();
    assert_eq!(fields, keyed);
}

/// A config.toml kept in a dotfiles folder and linked into place stays a link: nit writes the
/// file it names, where the dotfiles folder's own history sees the change.
#[test]
fn a_linked_config_file_is_written_through_and_stays_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let dotfiles = dir.path().join("dotfiles");
    let config = dir.path().join("config");
    std::fs::create_dir_all(&dotfiles).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(dotfiles.join("nit.toml"), "# mine\n").unwrap();
    std::os::unix::fs::symlink(dotfiles.join("nit.toml"), config.join("config.toml")).unwrap();
    let f = ConfigFile::at(config.join("config.toml"));
    f.set(&store(dir.path()), "diff.layout", &json!("unified"))
        .unwrap();
    let link = std::fs::symlink_metadata(config.join("config.toml")).unwrap();
    assert!(link.file_type().is_symlink());
    let kept = std::fs::read_to_string(dotfiles.join("nit.toml")).unwrap();
    assert!(
        kept.contains("# mine\n") && kept.contains("unified"),
        "{kept}"
    );
}

#[test]
fn a_file_that_cant_be_read_keeps_the_last_settings_and_isnt_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    std::fs::write(f.path(), "[appearance]\nwrap = true\n").unwrap();
    assert!(f.get().config.appearance.wrap);
    let bytes = b"[appearance]\nwrap = true\n# \xff\n";
    std::fs::write(f.path(), bytes).unwrap();
    let now = f.get();
    assert!(now.broken);
    assert!(now.config.appearance.wrap, "the last good settings stand");
    assert!(f.set(&st, "diff.layout", &json!("unified")).is_err());
    assert_eq!(std::fs::read(f.path()).unwrap(), bytes);
}

/// Settings offers every model Claude Code lists, and a field to type another in.
#[test]
fn any_model_claude_code_lists_can_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    f.set(&st, "ai.claude.model", &json!("claude-opus-5-5[1m]"))
        .unwrap();
    assert_eq!(prefs(&f.get().config).model, "claude-opus-5-5[1m]");
}

#[test]
fn a_move_into_the_file_that_fails_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    st.set_setting("prefs", &json!({"model": "opus"})).unwrap();
    st.set_setting("intel:abc", &json!(["rust"])).unwrap();
    std::fs::write(f.path(), "[diff\n").unwrap();
    migrate::once(&f, &st);
    migrate::repo(&f, &st, "intel:abc", "github.com/a/b");
    std::fs::write(f.path(), "").unwrap();
    migrate::once(&f, &st);
    migrate::repo(&f, &st, "intel:abc", "github.com/a/b");
    let c = f.get().config.clone();
    assert_eq!(c.ai.claude.model, "opus");
    assert_eq!(c.repo["github.com/a/b"].language_servers, ["rust"]);
}

/// Two nits saving at once (two `ConfigFile`s on one file, as the server and the CLI are): each
/// reads what the other wrote, so no save is lost.
#[test]
fn saves_from_two_nits_at_once_are_all_kept() {
    let dir = tempfile::tempdir().unwrap();
    let st = store(dir.path());
    let (a, b) = (file(dir.path()), file(dir.path()));
    let key = |who: &str, i: usize| format!("repo.\"github.com/{who}/{i}\".language-servers");
    std::thread::scope(|s| {
        for (who, f) in [("a", &a), ("b", &b)] {
            let (st, key) = (&st, &key);
            s.spawn(move || {
                for i in 0..20 {
                    f.set(st, &key(who, i), &json!(["rust"])).unwrap();
                }
            });
        }
    });
    let present = file(dir.path()).get().present.clone();
    for who in ["a", "b"] {
        for i in 0..20 {
            assert!(present.contains(&key(who, i)), "{} lost", key(who, i));
        }
    }
}

#[test]
fn a_write_that_cant_be_put_in_place_leaves_the_file_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    super::file::write_whole(&file, "[ai]\n").unwrap();
    // The rename fails: a folder has the file's name. What was there stays, with nothing beside it.
    let blocked = dir.path().join("blocked.toml");
    std::fs::create_dir_all(blocked.join("inside")).unwrap();
    assert!(super::file::write_whole(&blocked, "[diff]\n").is_err());
    assert!(blocked.join("inside").is_dir());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "[ai]\n");
    let mut names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["blocked.toml", "config.toml"]);
}

#[test]
fn a_key_can_bind_a_plugin_command_but_not_a_missing_action() {
    let keys = |action: &str| extra(&["keys".into(), action.into()], &json!(["g l"]));
    assert_eq!(
        keys("linear.open"),
        Ok(()),
        "a plugin's command, which nit can't list ahead"
    );
    assert_eq!(
        keys("no-such-action"),
        Err("there's no action \"no-such-action\"".into())
    );
    assert_eq!(
        keys("coreview-security"),
        Ok(()),
        "an action the page makes from a list, as the Shortcuts sheet lists it"
    );
}

#[test]
fn an_account_names_an_agent_and_a_folder_and_a_repository_picks_it() {
    let loaded = read(
        "[accounts.work]\nagent = \"claude\"\nfolder = \"~/.claude-work\"\nsigned-in-as = \"me@acme.com\"\n\n[repo.\"github.com/acme\".ai]\naccount = \"work\"\n",
        &Loaded::default(),
    );
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert_eq!(loaded.config.accounts["work"].agent, AccountAgent::Claude);
    assert_eq!(loaded.config.accounts["work"].folder, "~/.claude-work");
    assert_eq!(
        loaded.config.accounts["work"].signed_in_as.as_deref(),
        Some("me@acme.com")
    );

    // An exact origin picks it, and its agent is the reviewer.
    let scope = RepoScope {
        origin: Some("github.com/acme/shop".into()),
        main: std::path::PathBuf::new(),
        pick: None,
    };
    let (name, account) = loaded.config.account(Some(&scope)).unwrap().unwrap();
    assert_eq!(name, "work");
    assert_eq!(account.agent, AccountAgent::Claude);
    assert_eq!(
        prefs_for(&loaded.config, Some(&scope)).reviewer,
        Reviewer::Claude
    );

    // A repository under the organization picks it too.
    let scope = RepoScope {
        origin: Some("github.com/acme/other".into()),
        main: std::path::PathBuf::new(),
        pick: None,
    };
    assert!(loaded.config.account(Some(&scope)).unwrap().is_some());

    // No account named for another repository.
    let scope = RepoScope {
        origin: Some("github.com/elsewhere/x".into()),
        main: std::path::PathBuf::new(),
        pick: None,
    };
    assert!(loaded.config.account(Some(&scope)).unwrap().is_none());
}

#[test]
fn an_account_a_repository_names_but_nit_has_no_login_for_is_a_problem() {
    let toml = "[repo.\"github.com/acme\".ai]\naccount = \"nope\"\n";
    let loaded = read(toml, &Loaded::default());
    assert_eq!(loaded.problems.len(), 1, "{:?}", loaded.problems);
    assert_eq!(loaded.problems[0].line, Some(2));
    // AI is off there: the default login could be the wrong one.
    let scope = RepoScope {
        origin: Some("github.com/acme/shop".into()),
        main: std::path::PathBuf::new(),
        pick: None,
    };
    assert!(loaded.config.account(Some(&scope)).is_err());
}

#[test]
fn a_codex_account_cannot_say_who_it_is_signed_in_as() {
    let toml = "[accounts.work]\nagent = \"codex\"\nsigned-in-as = \"me@acme.com\"\n";
    let problems = read(toml, &Loaded::default()).problems;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].key, "accounts.work.signed-in-as");
    assert_eq!(problems[0].line, Some(3));
}

#[test]
fn an_account_says_how_it_signs_in_whatever_the_agent_does_elsewhere() {
    let scope = RepoScope {
        origin: Some("github.com/acme/shop".into()),
        main: std::path::PathBuf::new(),
        pick: None,
    };
    for (everywhere, own, auth) in [
        ("api-key", "account", Auth::Login),
        ("account", "api-key", Auth::ApiKey),
    ] {
        let toml = format!("[ai.claude]\nsign-in = \"{everywhere}\"\n[accounts.work]\nagent = \"claude\"\nsign-in = \"{own}\"\n[repo.\"github.com/acme\".ai]\naccount = \"work\"\n");
        let loaded = read(&toml, &Loaded::default());
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(prefs_for(&loaded.config, Some(&scope)).auth, auth);
    }
}

#[test]
fn an_account_runs_everywhere_until_a_scope_or_the_review_picks_another() {
    let loaded = read(
        "[ai]\nreviewer = \"codex\"\naccount = \"router\"\n[ai.nit]\nmodel = \"opus\"\n\
         [accounts.router]\nagent = \"nit\"\nprovider = \"compatible\"\nurl = \"https://openrouter.ai/api/v1\"\n\
         [accounts.gpt]\nagent = \"nit\"\nprovider = \"openai\"\nmodel = \"gpt-5\"\n\
         [accounts.work]\nagent = \"claude\"\n\
         [repo.\"github.com/acme\".ai]\naccount = \"work\"\n\
         [repo.\"github.com/plain\".ai]\nreviewer = \"claude\"\n\
         [repo.\"github.com/tuned\".ai.nit]\neffort = \"low\"\n",
        &Loaded::default(),
    );
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let config = &loaded.config;
    let runs = |scope: Option<&RepoScope>| {
        let name = config
            .account(scope)
            .unwrap()
            .map(|(name, _)| name.to_owned());
        (name, prefs_for(config, scope).reviewer)
    };
    let of = |name: &str| Some(name.to_owned());
    let at = |origin: &str| scope(Some(origin), Path::new("/nowhere"));

    assert_eq!(runs(None), (of("router"), Reviewer::Nit));
    assert_eq!(
        runs(Some(&at("github.com/other/x"))),
        (of("router"), Reviewer::Nit)
    );
    assert_eq!(
        runs(Some(&at("github.com/acme/x"))),
        (of("work"), Reviewer::Claude)
    );
    // A reviewer named there is not the account for everywhere.
    assert_eq!(
        runs(Some(&at("github.com/plain/x"))),
        (None, Reviewer::Claude)
    );
    assert_eq!(
        runs(Some(&at("github.com/tuned/x"))),
        (of("router"), Reviewer::Nit)
    );

    // `opus` is no model of the account's own server.
    let p = prefs_for(config, None);
    assert_eq!(p.nit_provider, Some(KeyProvider::Compatible));
    assert_eq!(
        (p.nit_url.as_str(), p.nit_model.as_str()),
        ("https://openrouter.ai/api/v1", "")
    );

    // What the review picks goes over its organization's.
    let mut picked = at("github.com/acme/x");
    picked.pick = Some(serde_json::from_value(json!({ "account": "gpt" })).unwrap());
    assert_eq!(runs(Some(&picked)), (of("gpt"), Reviewer::Nit));
    assert_eq!(prefs_for(config, Some(&picked)).nit_model, "gpt-5");
    picked.pick = Some(serde_json::from_value(json!({})).unwrap());
    assert_eq!(runs(Some(&picked)).0, of("work"));
}

#[test]
fn an_account_for_everywhere_that_nit_does_not_have_turns_ai_off() {
    let loaded = read("[ai]\naccount = \"nope\"\n", &Loaded::default());
    assert_eq!(loaded.problems.len(), 1, "{:?}", loaded.problems);
    assert_eq!(loaded.problems[0].key, "ai.account");
    assert!(loaded.config.account(None).is_err());
}
