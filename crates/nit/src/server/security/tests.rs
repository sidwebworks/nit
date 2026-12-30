use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use nit_app::conf::settings::{SecuritySeverity, Trivy, TrivyScanner};

const TRIVY: &str = include_str!("fixtures/trivy.sarif");
const SCORES: &str = include_str!("fixtures/scores.sarif");
const MISSING: &str = include_str!("fixtures/missing.sarif");

fn changed(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_owned()).collect()
}

fn read(
    text: &str,
    changed: &BTreeSet<String>,
    everything: bool,
    lowest: SecurityLevel,
) -> Result<(Vec<SecurityFinding>, usize), String> {
    sarif::read(
        text,
        &sarif::Scope {
            scanner: "trivy",
            name: "Trivy",
            root: Path::new("/work/repo"),
            changed,
            everything,
            lowest,
        },
    )
}

#[test]
fn findings_come_worst_first_once_each_with_their_lines_and_scanner() {
    let (found, outside) = read(
        TRIVY,
        &changed(&["package-lock.json", "Dockerfile", "config/dev.env"]),
        false,
        SecurityLevel::Low,
    )
    .unwrap();
    let seen: Vec<_> = found
        .iter()
        .map(|f| (f.rule.as_str(), f.severity, f.path.as_str(), f.line, f.end))
        .collect();
    assert_eq!(
        seen,
        vec![
            (
                "aws-access-key-id",
                SecurityLevel::Critical,
                "config/dev.env",
                3,
                3
            ),
            ("CVE-1", SecurityLevel::High, "package-lock.json", 18, 22),
            ("CVE-2", SecurityLevel::Medium, "package-lock.json", 33, 37),
            ("DS-0026", SecurityLevel::Low, "Dockerfile", 1, 1),
        ]
    );
    assert_eq!(outside, 0);
    assert!(found.iter().all(|f| f.scanner == "trivy"));
    // The title's first line; a link only where it's https.
    assert_eq!(found[1].title, "braces: unbounded input");
    assert_eq!(found[1].url.as_deref(), Some("https://avd.example/cve-1"));
    assert_eq!(found[3].url, None);
}

#[test]
fn a_rules_security_severity_score_gives_its_level_and_paths_are_read_from_the_checkout() {
    let (found, outside) = read(
        SCORES,
        &changed(&["web/package-lock.json", "go mod/go.sum", "Cargo.lock"]),
        false,
        SecurityLevel::Low,
    )
    .unwrap();
    let seen: Vec<_> = found
        .iter()
        .map(|f| (f.rule.as_str(), f.severity, f.path.as_str(), f.line, f.end))
        .collect();
    assert_eq!(
        seen,
        vec![
            (
                "GHSA-crit",
                SecurityLevel::Critical,
                "web/package-lock.json",
                9,
                9
            ),
            ("GHSA-high", SecurityLevel::High, "go mod/go.sum", 4, 4),
            ("GHSA-med", SecurityLevel::Medium, "Cargo.lock", 1, 1),
            ("GHSA-low", SecurityLevel::Low, "Cargo.lock", 12, 12),
        ],
        "an absolute path outside the checkout is left out"
    );
    assert_eq!(outside, 0);
}

#[test]
fn a_result_missing_its_rule_region_or_message_still_reads_and_one_without_a_file_doesnt() {
    let (found, outside) = read(
        MISSING,
        &changed(&["src/a.ts", "src/b.ts"]),
        false,
        SecurityLevel::Low,
    )
    .unwrap();
    let seen: Vec<_> = found
        .iter()
        .map(|f| {
            (
                f.rule.as_str(),
                f.title.as_str(),
                f.severity,
                f.path.as_str(),
                f.line,
            )
        })
        .collect();
    assert_eq!(
        seen,
        vec![
            (
                "no-eval",
                "eval of input",
                SecurityLevel::Medium,
                "src/a.ts",
                1
            ),
            (
                "A hard-coded password",
                "A hard-coded password",
                SecurityLevel::Medium,
                "src/b.ts",
                1
            ),
        ]
    );
    assert_eq!(outside, 0);
}

#[test]
fn findings_below_the_least_severity_are_left_out() {
    let (found, _) = read(
        TRIVY,
        &changed(&["package-lock.json", "Dockerfile", "config/dev.env"]),
        false,
        SecurityLevel::High,
    )
    .unwrap();
    let rules: Vec<_> = found.iter().map(|f| f.rule.as_str()).collect();
    assert_eq!(rules, vec!["aws-access-key-id", "CVE-1"]);
}

#[test]
fn findings_in_files_the_change_leaves_alone_are_counted_unless_everything_is_asked_for() {
    let (found, outside) =
        read(TRIVY, &changed(&["Dockerfile"]), false, SecurityLevel::Low).unwrap();
    assert_eq!((found.len(), outside), (1, 4));
    let (found, outside) =
        read(TRIVY, &changed(&["Dockerfile"]), true, SecurityLevel::Low).unwrap();
    assert_eq!((found.len(), outside), (4, 0));
}

#[test]
fn an_answer_that_isnt_sarif_says_so_and_nothing_printed_is_nothing_found() {
    let e = read("FATAL no db", &changed(&[]), false, SecurityLevel::Low).unwrap_err();
    assert!(e.starts_with("Trivy's answer isn't SARIF"), "{e}");
    assert_eq!(
        read("  \n", &changed(&[]), false, SecurityLevel::Low).unwrap(),
        (vec![], 0)
    );
    let e = read(
        r#"{"version":"2.0.0","runs":[]}"#,
        &changed(&[]),
        false,
        SecurityLevel::Low,
    )
    .unwrap_err();
    assert_eq!(e, "Trivy's answer is SARIF 2.0.0; nit reads SARIF 2.1.0");
    let e = read(r#"{"runs":[]}"#, &changed(&[]), false, SecurityLevel::Low).unwrap_err();
    assert_eq!(
        e,
        "Trivy's answer is missing SARIF's version; nit reads SARIF 2.1.0"
    );
}

async fn trivy_line(security: &Security) -> String {
    let plugins = nit_plugins::Plugins::new(
        PathBuf::from("."),
        nit_plugins::Limits::default(),
        |_| {},
        |_| {},
    );
    let options = security.core_options("trivy").unwrap();
    plugins.follow_options(move |name| {
        if name == "trivy" {
            options.clone()
        } else {
            serde_json::Map::default()
        }
    });
    let specs = plugins.core_scanners();
    let resolved = plugins.resolve_scanners(specs, ".").await;
    resolved
        .into_iter()
        .find(|s| s.id == "trivy")
        .unwrap()
        .command
        .join(" ")
}

#[tokio::test]
async fn the_settings_make_trivys_command_line() {
    assert_eq!(
        trivy_line(&Security::default()).await,
        "trivy fs --format sarif --quiet --scanners vuln,secret,misconfig --severity CRITICAL,HIGH,MEDIUM,LOW ."
    );
    let high = Security {
        severity: SecuritySeverity::High,
        trivy: Trivy {
            scanners: vec![TrivyScanner::Secret],
            ..Trivy::default()
        },
        ..Security::default()
    };
    assert!(trivy_line(&high)
        .await
        .contains("--scanners secret --severity CRITICAL,HIGH ."));
}

/// Finds only the programs named, as if each were in `/bin`.
fn only(installed: &'static [&'static str]) -> impl Fn(&str) -> Option<PathBuf> {
    move |program| {
        installed
            .contains(&program)
            .then(|| PathBuf::from(format!("/bin/{program}")))
    }
}

/// The scanners bundled as core plugins, as a scan gets them.
fn shipped() -> Vec<nit_plugins::Scanner> {
    let plugins = nit_plugins::Plugins::new(
        PathBuf::from("."),
        nit_plugins::Limits::default(),
        |_| {},
        |_| {},
    );
    plugins.core_scanners()
}

fn states(plans: &[Plan]) -> Vec<(&str, ScannerState)> {
    plans
        .iter()
        .map(|p| (p.run.id.as_str(), p.run.state))
        .collect()
}

#[test]
fn a_scanner_on_the_path_runs_one_that_isnt_is_missing_with_its_install_and_one_turned_off_is_off()
{
    let mut security = Security::default();
    security.grype.on = false;
    let planned = plans(
        &security,
        &shipped(),
        Path::new("/r"),
        only(&["trivy", "gitleaks"]),
    );
    assert_eq!(
        states(&planned),
        [
            ("trivy", ScannerState::Running),
            ("semgrep", ScannerState::Missing),
            ("osv-scanner", ScannerState::Missing),
            ("gitleaks", ScannerState::Running),
            ("grype", ScannerState::Off),
            ("snyk", ScannerState::Missing),
            ("dependabot", ScannerState::Running),
            ("code-scanning", ScannerState::Running),
        ]
    );
    let semgrep = &planned[1].run;
    let semgrep_install = if cfg!(target_os = "macos") {
        "brew install semgrep"
    } else {
        "pipx install semgrep"
    };
    assert_eq!(semgrep.fix.as_deref(), Some(semgrep_install));
    assert_eq!(planned[1].command, Vec::<String>::new());
    assert_eq!(
        planned[3].command.join(" "),
        "/bin/gitleaks dir --report-format sarif --report-path - --exit-code 0 --no-banner --redact --log-level error ."
    );
    assert!(
        planned[0].database,
        "Trivy is asked about its database first"
    );
    assert!(!planned[3].database);

    let nothing = Security {
        github: false,
        trivy: Trivy {
            scanners: vec![],
            ..Trivy::default()
        },
        ..Security::default()
    };
    let none = plans(&nothing, &shipped(), Path::new("/r"), only(&["trivy"]));
    assert_eq!(
        none[0].run.state,
        ScannerState::Off,
        "Trivy with nothing to look for"
    );
    assert!(none.iter().all(|p| p.run.source != ScannerSource::Github));
}

#[tokio::test]
async fn only_a_scanner_that_isnt_installed_is_told_how_to_install_it_scanning_done_or_failed() {
    let mut security = Security::default();
    security.grype.on = false;
    let planned = plans(&security, &shipped(), Path::new("/r"), only(&["trivy"]));
    let said = |id: &str| {
        let run = &planned.iter().find(|p| p.run.id == id).unwrap().run;
        (run.state, run.link.is_some())
    };
    assert_eq!(said("trivy"), (ScannerState::Running, false));
    assert_eq!(said("semgrep"), (ScannerState::Missing, true));
    assert_eq!(said("grype"), (ScannerState::Off, false));

    // Trivy's run as it ends, done or failed, starts from the one that ran.
    let dir = tempfile::tempdir().unwrap();
    let trivy = planned.iter().find(|p| p.run.id == "trivy").unwrap();
    let ends: [(&str, &'static [i32], ScannerState); 2] = [
        ("exit 0", &[0], ScannerState::Done),
        ("exit 3", &[], ScannerState::Failed),
    ];
    for (script, nothing_to_scan, state) in ends {
        let p = Plan {
            run: trivy.run.clone(),
            command: sh(script),
            nothing_to_scan: nothing_to_scan.to_vec(),
            database: trivy.database,
        };
        let Outcome::Ran(runs) =
            run_scanner(&p, dir.path(), &changed(&[]), (SecurityLevel::Low, false)).await
        else {
            panic!("a scanner of nit's ran");
        };
        let run = &runs[0].0;
        assert_eq!((run.state, &run.link, &run.fix), (state, &None, &None));
    }
}

#[test]
fn a_plugins_scanner_runs_its_own_command_or_is_missing_saying_which_program() {
    let theirs = [
        nit_plugins::Scanner {
            id: "acme.rules".into(),
            name: "Acme rules".into(),
            command: vec!["acme-scan".into(), "--sarif".into()],
            about: String::new(),
            install: None,
            link: None,
            nothing_to_scan: vec![],
            core: false,
            dynamic_args: false,
        },
        nit_plugins::Scanner {
            id: "acme.gone".into(),
            name: "Gone".into(),
            command: vec!["gone-scan".into()],
            about: String::new(),
            install: None,
            link: None,
            nothing_to_scan: vec![],
            core: false,
            dynamic_args: false,
        },
    ];
    let planned = plans(
        &Security::default(),
        &theirs,
        Path::new("/r"),
        only(&["acme-scan"]),
    );
    let acme = planned.iter().find(|p| p.run.id == "acme.rules").unwrap();
    assert_eq!(acme.run.source, ScannerSource::Plugin);
    assert_eq!(acme.command, ["/bin/acme-scan", "--sarif"]);
    let gone = planned.iter().find(|p| p.run.id == "acme.gone").unwrap();
    assert_eq!(gone.run.state, ScannerState::Missing);
    assert!(gone
        .run
        .error
        .as_deref()
        .unwrap()
        .contains("Its command, gone-scan, isn't on your PATH"));
}

#[test]
fn settings_lists_each_scanner_with_its_switch_and_how_to_install_a_missing_one() {
    let mut security = Security::default();
    security.snyk.on = false;
    let mut theirs = shipped();
    theirs.push(nit_plugins::Scanner {
        id: "acme.rules".into(),
        name: "Acme rules".into(),
        command: vec!["acme-scan".into()],
        about: String::new(),
        install: None,
        link: None,
        nothing_to_scan: vec![],
        core: false,
        dynamic_args: false,
    });
    let listed = listing(&security, &theirs, only(&["trivy"])).scanners;
    let said: Vec<_> = listed
        .iter()
        .map(|s| (s.id.as_str(), s.key.as_deref(), s.on, s.installed))
        .collect();
    assert_eq!(
        said,
        [
            ("trivy", Some("security.trivy.on"), true, true),
            ("semgrep", Some("security.semgrep.on"), true, false),
            ("osv-scanner", Some("security.osv-scanner.on"), true, false),
            ("gitleaks", Some("security.gitleaks.on"), true, false),
            ("grype", Some("security.grype.on"), true, false),
            ("snyk", Some("security.snyk.on"), false, false),
            ("acme.rules", None, true, false),
            ("github", Some("security.github"), true, true),
        ]
    );
    // Gitleaks has no one command off a Mac: its guide says how.
    let gitleaks_install = cfg!(target_os = "macos").then_some("brew install gitleaks");
    assert_eq!(listed[3].install.as_deref(), gitleaks_install);
    assert!(listed[3].link.is_some());
    assert_eq!(listed[6].about, "From your plugin acme.");
}

#[test]
fn only_a_mac_is_told_to_install_a_scanner_with_homebrew() {
    let brewed: Vec<String> = shipped()
        .iter()
        .filter(|s| s.install.as_deref().is_some_and(|c| c.starts_with("brew ")))
        .map(|s| s.id.clone())
        .collect();
    if cfg!(target_os = "macos") {
        assert_eq!(brewed.len(), 5, "{brewed:?}");
    } else {
        assert!(brewed.is_empty(), "{brewed:?}");
    }
}

#[test]
fn forge_plugin_alert_answers_map_to_findings_and_states() {
    let value = serde_json::json!({
        "settings": "https://github.com/o/r/settings/security_analysis",
        "dependabot": {
            "state": "found",
            "alerts": [{
                "scanner": "dependabot",
                "path": "package-lock.json",
                "line": 1,
                "end": 1,
                "severity": "high",
                "rule": "CVE-1",
                "title": "Command Injection in lodash",
            }],
        },
        "code_scanning": { "state": "no_access", "message": "Resource not accessible" },
    });
    let alerts =
        alerts_of(nit_plugins::forge::answer::<nit_plugins::forge::SecurityAlerts>(value).unwrap());
    assert_eq!(
        alerts.settings,
        "https://github.com/o/r/settings/security_analysis"
    );
    let Alerts::Found(found) = alerts.dependabot else {
        panic!("dependabot alerts");
    };
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "package-lock.json");
    assert_eq!(found[0].severity, SecurityLevel::High);
    assert_eq!(found[0].url, None);
    assert_eq!(
        alerts.code_scanning,
        Alerts::NoAccess("Resource not accessible".into())
    );
}

fn alert(path: &str, severity: SecurityLevel) -> SecurityFinding {
    SecurityFinding {
        scanner: DEPENDABOT.into(),
        path: path.into(),
        line: 1,
        end: 1,
        severity,
        rule: "CVE-9".into(),
        title: "t".into(),
        url: None,
    }
}

#[test]
fn githubs_alerts_show_for_the_changed_files_and_say_the_way_out_when_github_wont_give_them() {
    let alerts = SecurityAlerts {
        dependabot: Alerts::Found(vec![
            alert("package-lock.json", SecurityLevel::High),
            alert("other/package-lock.json", SecurityLevel::High),
            alert("package-lock.json", SecurityLevel::Low),
        ]),
        code_scanning: Alerts::NoAccess("Resource not accessible".into()),
        settings: "https://github.com/o/r/settings/security_analysis".into(),
    };
    let runs = github_runs(
        alerts,
        &changed(&["package-lock.json"]),
        false,
        SecurityLevel::Medium,
        5,
    );
    let (deps, found, outside) = &runs[0];
    assert_eq!(
        (deps.state, deps.source, deps.found, found.len(), *outside),
        (ScannerState::Done, ScannerSource::Github, 1, 1, 1)
    );
    let (code, ..) = &runs[1];
    assert_eq!(code.state, ScannerState::NoAccess);
    assert_eq!(
        code.fix.as_deref(),
        Some("gh auth refresh -s security_events")
    );
    assert!(code
        .error
        .as_deref()
        .unwrap()
        .starts_with("Your GitHub sign-in can't read Code scanning alerts"));

    let off = SecurityAlerts {
        dependabot: Alerts::Disabled("Dependabot alerts are disabled for this repository.".into()),
        code_scanning: Alerts::Failed("Server Error".into()),
        settings: "https://github.com/o/r/settings/security_analysis".into(),
    };
    let runs = github_runs(off, &changed(&[]), false, SecurityLevel::Low, 5);
    assert_eq!(runs[0].0.state, ScannerState::Disabled);
    assert_eq!(
        runs[0].0.link.as_deref(),
        Some("https://github.com/o/r/settings/security_analysis")
    );
    assert_eq!(runs[1].0.state, ScannerState::Failed);
}

fn sh(script: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), script.into()]
}

#[tokio::test]
async fn a_scan_that_prints_nothing_fails_with_its_last_words_unless_there_was_nothing_to_scan() {
    let dir = tempfile::tempdir().unwrap();
    let e = sarif::run(
        dir.path(),
        "Trivy",
        &sh("echo starting >&2; echo 'no database' >&2; exit 3"),
        &[],
    )
    .await
    .unwrap_err();
    assert_eq!(e, "Trivy stopped with code 3: starting\nno database");
    // A shim that says the cause first and how to find out more after it keeps the cause.
    let e = sarif::run(
        dir.path(),
        "Gitleaks",
        &sh("echo 'loading' >&2; echo 'No version is set' >&2; echo >&2; echo 'Version: 1' >&2; echo 'Run with --verbose' >&2; exit 1"),
        &[],
    )
    .await
    .unwrap_err();
    assert_eq!(
        e,
        "Gitleaks stopped with code 1: No version is set\nVersion: 1\nRun with --verbose"
    );
    assert_eq!(
        sarif::run(dir.path(), "Trivy", &sh("echo '{}'"), &[])
            .await
            .unwrap()
            .trim(),
        "{}"
    );
    assert_eq!(
        sarif::run(dir.path(), "OSV-Scanner", &sh("exit 128"), &[128])
            .await
            .unwrap(),
        ""
    );
}

#[tokio::test]
async fn a_scanner_that_crashes_says_its_panic_not_its_stack() {
    let dir = tempfile::tempdir().unwrap();
    let e = sarif::run(
        dir.path(),
        "Trivy",
        &sh("echo 'scanning' >&2; echo 'panic: runtime error: invalid memory address' >&2; echo '[signal SIGSEGV]' >&2; echo 'goroutine 1 [running]:' >&2; echo 'runtime/asm_arm64.s:1039 +0x4' >&2; echo 'created by net/http/internal/http2' >&2; exit 2"),
        &[],
    )
    .await
    .unwrap_err();
    assert_eq!(
        e,
        "Trivy stopped with code 2: panic: runtime error: invalid memory address"
    );
    let e = sarif::run(
        dir.path(),
        "Gitleaks",
        &sh("echo 'fatal error: concurrent map writes' >&2; echo 'goroutine 7 [running]:' >&2; exit 2"),
        &[],
    )
    .await
    .unwrap_err();
    assert_eq!(
        e,
        "Gitleaks stopped with code 2: fatal error: concurrent map writes"
    );
}

#[tokio::test]
async fn a_scan_stopped_takes_its_whole_process_group_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!(
        "echo $$ > {}; sleep 30 & sleep 30; wait",
        pid_file.display()
    );
    let root = dir.path().to_owned();
    let task = tokio::spawn(async move { sarif::run(&root, "Trivy", &sh(&script), &[]).await });
    let pid = loop {
        if let Some(p) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|t| t.trim().parse::<i32>().ok())
        {
            break rustix::process::Pid::from_raw(p).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    task.abort();
    let started = Instant::now();
    while rustix::process::test_kill_process_group(pid).is_ok() {
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the group is still running"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn scan_of(key: &str, state: ScannerState) -> SecurityScan {
    SecurityScan {
        seq: 0,
        key: key.into(),
        started_at: 0,
        scanners: vec![run_of("trivy", "Trivy", ScannerSource::Nit, state)],
        findings: vec![],
        outside: 0,
    }
}

#[tokio::test]
async fn a_co_review_waits_for_the_running_scan_of_its_patch_and_not_for_another() {
    let scans = Arc::new(Scans::default());
    scans.set(scan_of("now", ScannerState::Running));
    let later = Arc::clone(&scans);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        later.set(scan_of("other", ScannerState::Done));
        tokio::time::sleep(Duration::from_millis(30)).await;
        later.set(scan_of("now", ScannerState::Done));
    });
    let settled = scans.settled("now", Duration::from_secs(5)).await.unwrap();
    assert_eq!((settled.key.as_str(), settled.running()), ("now", false));
}

#[tokio::test]
async fn a_scan_still_running_when_the_wait_is_up_is_given_as_it_is() {
    let scans = Scans::default();
    scans.set(scan_of("now", ScannerState::Running));
    let settled = scans
        .settled("now", Duration::from_millis(20))
        .await
        .unwrap();
    assert!(settled.running());
    assert!(scans
        .settled("gone", Duration::from_millis(20))
        .await
        .is_none());
}

/// A scan's task that runs until it's stopped.
fn forever() -> tokio::task::AbortHandle {
    tokio::spawn(std::future::pending::<()>()).abort_handle()
}

#[tokio::test]
async fn a_scan_started_while_its_like_runs_leaves_it_running_and_again_replaces_it() {
    let scans = Scans::default();
    let first = forever();
    let shown = scans.begin(scan_of("a", ScannerState::Running), false, |_| {
        first.clone()
    });
    assert!(shown.is_some());

    let unused = forever();
    let twice = scans.begin(scan_of("a", ScannerState::Running), false, |_| {
        unused.clone()
    });
    assert!(twice.is_none(), "the running scan goes on");
    tokio::task::yield_now().await;
    assert!(!first.is_finished());

    let again = forever();
    let replaced = scans
        .begin(scan_of("a", ScannerState::Running), true, |_| again.clone())
        .unwrap();
    tokio::task::yield_now().await;
    assert!(first.is_finished(), "the scan it replaced stopped");
    assert_eq!(scans.now().map(|n| n.seq), Some(replaced.seq));
    unused.abort();
    again.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scans_started_at_once_leave_shown_the_one_whose_task_runs() {
    let scans = Arc::new(Scans::default());
    let tasks = Arc::new(std::sync::Mutex::new(Vec::new()));
    let starts: Vec<_> = (0..16_i64)
        .map(|n| {
            let (scans, tasks) = (Arc::clone(&scans), Arc::clone(&tasks));
            tokio::spawn(async move {
                let mut scan = scan_of("a", ScannerState::Running);
                scan.started_at = n;
                scans.begin(scan, true, |scan| {
                    let task = forever();
                    tasks.lock().unwrap().push((scan.started_at, task.clone()));
                    task
                });
            })
        })
        .collect();
    for start in starts {
        start.await.unwrap();
    }
    tokio::task::yield_now().await;
    let tasks = std::mem::take(&mut *tasks.lock().unwrap());
    let running: Vec<i64> = tasks
        .iter()
        .filter(|(_, t)| !t.is_finished())
        .map(|(at, _)| *at)
        .collect();
    assert_eq!(running.len(), 1, "one scan runs");
    assert_eq!(scans.now().map(|n| n.started_at), running.first().copied());
    for (_, task) in tasks {
        task.abort();
    }
}

#[test]
fn a_settled_scan_is_kept_by_its_key_and_a_running_one_isnt() {
    let scans = Scans::default();
    scans.set(scan_of("a", ScannerState::Running));
    scans.set(scan_of("b", ScannerState::NeedsDatabase));
    scans.set(scan_of("a", ScannerState::Done));
    let kept: Vec<String> = scans.lock().kept.iter().map(|k| k.key.clone()).collect();
    assert_eq!(kept, ["a", "b"]);
}

#[test]
fn trivy_has_its_database_when_its_version_names_it() {
    let full = r#"{"Version":"0.77.0","VulnerabilityDB":{"Version":2,"UpdatedAt":"2026-12-26T01:21:17Z"},"CheckBundle":{"Digest":"sha256:b5"}}"#;
    assert!(scanners::downloaded(full));
    assert!(
        !scanners::downloaded(r#"{"Version":"0.77.0"}"#),
        "an empty cache"
    );
    assert!(
        scanners::downloaded("FATAL something else"),
        "an answer nit can't read lets Trivy say what's wrong"
    );
}

#[test]
fn only_scanning_dependencies_needs_the_database() {
    let needs = |scanners: Vec<TrivyScanner>| {
        let security = Security {
            trivy: Trivy {
                scanners,
                ..Trivy::default()
            },
            ..Security::default()
        };
        scanners::needs_database("trivy", &security)
    };
    assert!(needs(vec![TrivyScanner::Vuln, TrivyScanner::Secret]));
    assert!(!needs(vec![TrivyScanner::Secret, TrivyScanner::Misconfig]));
}
