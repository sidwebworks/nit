use super::*;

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
    for e in entries(&with_keys, Some("github.com/a/b")) {
        let key = e["key"].as_str().unwrap();
        assert!(
            e["doc"]
                .as_str()
                .is_some_and(|d| !d.is_empty() && !d.contains('\n')),
            "{key} has no one-line description"
        );
        assert!(
            ["boolean", "number", "integer", "string", "enum", "array"]
                .contains(&e["type"].as_str().unwrap()),
            "{key}: {}",
            e["type"]
        );
        if key != "keys.next-file" {
            assert_eq!(e["changed"], false, "{key}");
            assert_eq!(e["from"], "default");
        }
    }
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
        "[keys]\nno-such-action = [\"h\"]\nsearch = [\"Hyper+j\"]\n\n[repo.x]\nlanguage-servers = [\"cobol\"]\n",
        &Loaded::default(),
    );
    let keys: Vec<&str> = bad.problems.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "keys.no-such-action",
            "keys.search",
            "repo.x.language-servers"
        ]
    );
    assert!(
        bad.config.keys.is_empty()
            && bad
                .config
                .repo
                .get("x")
                .is_none_or(|r| r.language_servers.is_empty())
    );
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
    assert_eq!(keys, ["repo.x.language-servers", "language-servers.nix"]);
    assert_eq!(half.problems[1].line, Some(1));
    assert!(half.problems[1].message.contains("needs the extensions"));
}

#[test]
fn a_server_nit_does_not_know_leaves_the_others_on() {
    let on = "[repo.x]\nlanguage-servers = [\"nix\", \"rust\"]\n";
    let typo =
        "[language-servers.nix]\ncommand = [\"nixd\"]\nextensions = { \".nix\" = \"nix\" }\n";
    let declared = typo.replace(".nix\"", "nix\"");
    let both = read(&format!("{declared}{on}"), &Loaded::default());
    assert!(both.problems.is_empty(), "{:?}", both.problems);
    // Half of one, or one taken away: as nit starts, and as the file changes under it.
    for text in [format!("{typo}{on}"), on.to_owned()] {
        for last in [&Loaded::default(), &both] {
            let now = read(&text, last);
            assert_eq!(now.config.repo["x"].language_servers, ["rust"]);
            let said = &now.problems[0];
            assert_eq!(said.key, "repo.x.language-servers");
            assert!(said.message.starts_with("no language server \"nix\" ("));
        }
    }
    // Not a list of ids at all: nothing in it to keep.
    let wrong = read("[repo.x]\nlanguage-servers = [1, \"rust\"]\n", &both);
    assert_eq!(wrong.problems.len(), 1);
    assert_eq!(wrong.config.repo["x"].language_servers, ["nix", "rust"]);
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
    let patch = json!({"inlineChanges": "word", "auth": "apiKey", "codexModel": "  gpt-5  ", "pollSeconds": 0, "syncViewed": false, "unknown": 1});
    set_all(&f, &st, &prefs_patch(&patch)).unwrap();
    let c = f.get().config.clone();
    assert_eq!(c.diff.inline_changes, Inline::Words);
    assert_eq!(c.ai.claude.sign_in, SignIn::ApiKey);
    assert_eq!(c.ai.codex.model, "gpt-5");
    assert_eq!(c.github.poll_seconds, 0);
    assert!(!c.github.sync_viewed);
    let p = prefs(&c);
    assert_eq!(p.inline_changes, "word");
    assert_eq!(p.auth, "apiKey");
    assert_eq!(p.codex_model, "gpt-5");
    assert_eq!(prefs(&Config::default()), crate::types::Prefs::default());
    let t = theme(json!({"mode": "dark", "vars": {"a": 1}}), &c);
    assert_eq!(t["mode"], "system", "the config wins");
    assert_eq!(t["vars"]["a"], 1, "the colours stay");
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
        &json!({"mode": "dark", "lightThemeName": "night-owl-light", "vars": {}}),
    )
    .unwrap();
    st.set_setting("layout", &json!({"style": "unified", "sidebar": false}))
        .unwrap();
    st.set_setting("intel:abc", &json!(["rust"])).unwrap();
    std::fs::write(f.path(), "[appearance]\nwrap = false\n").unwrap();
    migrate(&f, &st);
    migrate_repo(&f, &st, "intel:abc", "github.com/a/b");
    let c = f.get().config.clone();
    assert!(!c.appearance.wrap, "what the file says wins");
    assert_eq!(c.ai.claude.model, ClaudeModel::Opus);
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
    migrate(&f, &st);
    assert_eq!(f.get().config.ai.claude.model, ClaudeModel::Opus);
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

#[test]
fn a_move_into_the_file_that_fails_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let (st, f) = (store(dir.path()), file(dir.path()));
    st.set_setting("prefs", &json!({"model": "opus"})).unwrap();
    st.set_setting("intel:abc", &json!(["rust"])).unwrap();
    std::fs::write(f.path(), "[diff\n").unwrap();
    migrate(&f, &st);
    migrate_repo(&f, &st, "intel:abc", "github.com/a/b");
    std::fs::write(f.path(), "").unwrap();
    migrate(&f, &st);
    migrate_repo(&f, &st, "intel:abc", "github.com/a/b");
    let c = f.get().config.clone();
    assert_eq!(c.ai.claude.model, ClaudeModel::Opus);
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
