//! Updating nit from the page: the offer when a newer version is out, and the update itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::Daemon;
use crate::app::release::{self, Kind};
use crate::server::fail;
use crate::this_nit::VERSION;
use nit_app::error::NitError;
use nit_app::sync::lock;
use nit_app::term;
use nit_app::upgrade;

fn offer(latest: &str) -> nit_app::types::LiveEvent {
    nit_app::types::LiveEvent::Update {
        current: VERSION.to_owned(),
        latest: latest.to_owned(),
        install: release::install_kind().name().to_owned(),
        auto: auto_install(),
    }
}

/// The setting: install a newer nit without being asked (`updates.auto-install`).
fn auto_install() -> bool {
    nit_app::conf::file::ConfigFile::shared()
        .get()
        .config
        .updates
        .auto_install
}

/// Whether this nit installs a newer one itself: the setting is on, and it is a release that
/// updates itself. Homebrew owns its copy, and a build from source has no release to fetch.
fn installs_itself(setting: bool, install: Kind) -> bool {
    setting && install == Kind::Binary
}

/// Whether a staged nit may take over now: no review has an AI job or an apply run going, and no
/// language server is being installed.
fn may_switch(busy: impl IntoIterator<Item = bool>) -> bool {
    !busy.into_iter().any(|busy| busy)
}

/// How often a staged nit looks whether it may take over, and how long a fetch that failed
/// waits before the next try.
const LOOK_AGAIN: Duration = Duration::from_secs(5);
const TRY_AGAIN: Duration = Duration::from_mins(30);

/// A page that opens has GitHub asked again when the last answer is this old.
const ON_PAGE_OPEN: i64 = 10 * 60 * 1000;

/// Looks for a newer nit (asking GitHub when the last answer is `within` old) and offers it to
/// every page that hasn't heard of it. A failure is silent: the next look is the retry.
async fn check(d: Arc<Daemon>, within: i64) {
    let Some(latest) = release::newer_release(within).await else {
        return;
    };
    if d.updater.updating.load(Ordering::SeqCst) {
        return;
    }
    let auto = auto_install();
    {
        let mut offered = lock(&d.updater.offered);
        let now = (latest.clone(), auto);
        if offered.as_ref() != Some(&now) {
            upgrade::publish(&offer(&latest), true);
            *offered = Some(now);
        }
    }
    // A nit built from source is someone working on nit, who is told in the page alone.
    if release::install_kind() != Kind::Source {
        d.notify(&crate::notes::Note {
            kind: crate::notes::Kind::Update,
            key: format!("update:{latest}"),
            title: format!("nit {latest} is out"),
            body: if auto {
                "It installs itself when no AI job is running.".into()
            } else {
                "Click to update it from nit.".into()
            },
            to: "/".into(),
        });
    }
    if installs_itself(auto, release::install_kind())
        && !d.updater.installing.swap(true, Ordering::SeqCst)
    {
        tokio::spawn(install_when_idle(Arc::clone(&d), latest.clone()));
    }
}

/// Fetches and checks `version` in the background, waits until no review has AI work going,
/// then switches to it: the new nit takes over on the same port and every page loads again
/// onto it. Turning the setting off, or updating by hand meanwhile, drops it. A fetch that fails
/// is said once in the log and tried again later.
async fn install_when_idle(d: Arc<Daemon>, version: String) {
    let version = &version;
    let u = &d.updater;
    let staged = match release::stage(version, &|_, _, _| {}).await {
        Ok(staged) => staged,
        Err(e) => {
            term::error(&e);
            tokio::time::sleep(TRY_AGAIN).await;
            u.installing.store(false, Ordering::SeqCst);
            return;
        }
    };
    term::log(
        &format!("↑ nit {version} is ready: it takes over when no AI job is running"),
        &[],
    );
    let mut stopping = d.stopping.subscribe();
    loop {
        tokio::select! {
            () = tokio::time::sleep(LOOK_AGAIN) => {}
            _ = stopping.wait_for(|stop| *stop) => break,
        }
        if !auto_install() || u.updating.load(Ordering::SeqCst) {
            break;
        }
        let busy = d.open_reviews().into_iter().map(|o| o.state.agent.busy());
        if !may_switch(busy.chain([nit_lsp::installing()]))
            || u.updating.swap(true, Ordering::SeqCst)
        {
            continue;
        }
        u.progress("restart", 0, 0);
        match release::switch_to(&staged).and_then(|exe| start_new(&d, &exe)) {
            Ok(()) => {
                term::log(
                    &format!("↑ Updated to nit {version}: the new one takes over"),
                    &[],
                );
                let _ = d.stopping.send(true);
            }
            Err(e) => {
                term::error(&e);
                u.updating.store(false, Ordering::SeqCst);
                u.ended();
                upgrade::remember(&offer(version));
            }
        }
        u.installing.store(false, Ordering::SeqCst);
        return;
    }
    release::discard(&staged);
    u.installing.store(false, Ordering::SeqCst);
}

/// The one account of nit's own update, for every page of every review and the Launchpad: an
/// update under way (with its step and when it began), why the last one didn't happen, or that
/// this nit took over from an older one; none is `null`. A page reads it as it loads
/// (`/api/about`) and hears each step after; none keeps a state of its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) enum UpdateStatus {
    Running {
        /// The step `LiveEvent::UpdateProgress` says.
        #[cfg_attr(
            test,
            ts(
                type = "\"start\" | \"download\" | \"install\" | \"brew\" | \"brew-download\" | \"restart\""
            )
        )]
        stage: String,
        done: u64,
        total: u64,
        since: i64,
    },
    Failed {
        reason: String,
        at: i64,
    },
    Updated {
        to: String,
        at: i64,
    },
}

/// nit's own update, for the whole server.
#[derive(Default)]
pub struct Updater {
    status: std::sync::Mutex<Option<UpdateStatus>>,
    /// An update is under way: by hand, or a staged nit taking over.
    updating: AtomicBool,
    /// A release is being fetched to install itself, or waits for nothing to be running.
    installing: AtomicBool,
    /// The version every page has been offered and whether nit said it installs it itself, so
    /// each page hears of it once (and once more when the setting changes).
    offered: std::sync::Mutex<Option<(String, bool)>>,
}

/// How long an update's end is said, done or failed: long enough for every open page to hear
/// it (one with no live connection asks every two seconds), not so long that a tab opened
/// later is told of an update it never saw.
const SAID_FOR: i64 = 2 * 60 * 1000;

impl Updater {
    fn status(&self) -> Option<UpdateStatus> {
        let mut status = lock(&self.status);
        let at = match &*status {
            Some(UpdateStatus::Failed { at, .. } | UpdateStatus::Updated { at, .. }) => *at,
            _ => return status.clone(),
        };
        if nit_app::types::now_ms() - at > SAID_FOR {
            *status = None;
        }
        status.clone()
    }

    /// This nit was started to take over from an older one: each open page says so once.
    pub(super) fn took_over(&self) {
        *lock(&self.status) = Some(UpdateStatus::Updated {
            to: VERSION.to_owned(),
            at: nit_app::types::now_ms(),
        });
    }

    /// Tells every page how an update is going, and keeps it for a page that asks later.
    fn progress(&self, stage: &str, done: u64, total: u64) {
        let since = {
            let mut status = lock(&self.status);
            let since = match &*status {
                Some(UpdateStatus::Running { since, .. }) => *since,
                _ => nit_app::types::now_ms(),
            };
            *status = Some(UpdateStatus::Running {
                stage: stage.to_owned(),
                done,
                total,
                since,
            });
            since
        };
        upgrade::publish(
            &nit_app::types::LiveEvent::UpdateProgress {
                stage: stage.to_owned(),
                done,
                total,
                since,
            },
            true,
        );
    }

    /// The update ended without a new nit: nothing is under way any more.
    fn ended(&self) {
        *lock(&self.status) = None;
    }

    /// The update a page asked for didn't happen, and why: for a page that hears nothing live.
    fn failed(&self, reason: &str) {
        *lock(&self.status) = Some(UpdateStatus::Failed {
            reason: reason.to_owned(),
            at: nit_app::types::now_ms(),
        });
    }
}

/// Starts the newly installed nit, which waits for this one to stop and takes its place: on the
/// same port, and a login service again if this one is.
fn start_new(d: &Daemon, exe: &std::path::Path) -> anyhow::Result<()> {
    let mut args = vec!["daemon", "--takeover"];
    if d.service() {
        args.push("--service");
    }
    crate::link::start(exe, &args).map_err(|e| {
        NitError::new(
            "The new nit didn't start",
            Some(e.to_string()),
            Some("Run nit again to start it.".into()),
        )
        .into()
    })
}

/// Looks for a newer nit as the server starts and every hour after, and offers it to every
/// page. Each minute between, it looks at what it last found again: a setting that changed
/// (install it yourself) is acted on then, without asking GitHub. Nothing when checks are off.
pub(super) async fn offer_updates(d: Arc<Daemon>) {
    if release::checks_off() {
        return;
    }
    check(Arc::clone(&d), 0).await;
    let mut tick = tokio::time::interval(Duration::from_mins(1));
    tick.tick().await;
    loop {
        tick.tick().await;
        check(Arc::clone(&d), release::HOUR).await;
    }
}

/// A page was opened: the moment someone is there to tell, so look now rather than within the
/// hour (unless GitHub was asked in the last ten minutes).
pub(super) fn page_opened(d: &Arc<Daemon>) {
    if !release::checks_off() {
        tokio::spawn(check(Arc::clone(d), ON_PAGE_OPEN));
    }
}

/// What Settings' About page shows: this nit, how it was installed, a newer release when the
/// last check found one (`?fresh=1` asks GitHub now), and whether it starts at login.
pub(super) async fn about(
    State(d): State<Arc<Daemon>>,
    axum::extract::Query(fresh): axum::extract::Query<crate::server::Fresh>,
) -> Json<AboutNit> {
    let within = if fresh.asked() { 0 } else { release::HOUR };
    Json(AboutNit {
        version: VERSION.to_owned(),
        install: release::install_kind(),
        latest: release::newer_release(within).await,
        build: crate::this_nit::build(),
        update: d.updater.status(),
        auto: auto_install(),
        checks: !release::checks_off(),
        service: crate::login_service::installed(),
        can_start_at_login: crate::login_service::Manager::here().available(),
        offer_login: offers_login(&d),
        notes_from: crate::app::changes::unseen(&d.settings),
    })
}

/// `GET /api/v1/about`: this nit, a newer release if one is out, and whether it starts at login.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct AboutNit {
    version: String,
    install: Kind,
    latest: Option<String>,
    /// nit is set to install updates itself (`updates.auto-install`).
    auto: bool,
    /// False when `NIT_NO_UPDATE_CHECK=1` turned the hourly check off.
    checks: bool,
    /// nit starts at login.
    service: bool,
    /// This system can start nit at login: launchd, or a systemd that runs your services.
    can_start_at_login: bool,
    /// Starting at login is to be offered: you have reviewed something, and weren't asked.
    offer_login: bool,
    /// The nit answering: another one after an update means the page loads again.
    build: String,
    update: Option<UpdateStatus>,
    /// The version whose notes were last shown, when this nit's haven't been.
    notes_from: Option<String>,
}

/// How many of the log's last lines a report may carry.
const LOG_LINES: usize = 40;

/// The end of nit's log, for a bug report you chose to add it to.
pub(super) async fn log_tail() -> Json<serde_json::Value> {
    let lines = tokio::task::spawn_blocking(|| {
        crate::this_nit::last_lines(&crate::this_nit::files().log, LOG_LINES)
    })
    .await
    .unwrap_or_default();
    Json(json!({ "lines": lines }))
}

/// Whether starting at login was offered (or turned on or off) before: it is offered once.
const LOGIN_OFFERED: &str = "login-offered";

/// Whether to offer starting at login now: once you have reviewed something, where nit can do it.
fn offers_login(d: &Daemon) -> bool {
    !crate::login_service::installed()
        && !nit_app::env::second_copy()
        && crate::login_service::Manager::here().available()
        && d.settings.setting(LOGIN_OFFERED).is_null()
        && !super::specs().is_empty()
}

/// Starting at login was answered: it isn't offered again.
fn login_answered(d: &Daemon) {
    if let Err(e) = d.settings.set_setting(LOGIN_OFFERED, &json!(true)) {
        term::warn(&format!(
            "Couldn't save that start at login was answered: {e}"
        ));
    }
}

/// "Not now" on the offer to start at login.
pub(super) async fn login_declined(State(d): State<Arc<Daemon>>) -> Response {
    login_answered(&d);
    Json(json!({})).into_response()
}

/// The About page's switch: nit starts at login, or no longer does. The server that runs is a
/// login service from now on: it stays up, and one that replaces it does too.
pub(super) async fn login_service(
    State(d): State<Arc<Daemon>>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let on = body["on"] == true;
    match crate::login_service::set(on).await {
        Ok(()) => {
            d.set_service(on);
            login_answered(&d);
        }
        Err(e) => {
            return fail(500, format!("Couldn't change start at login: {e}")).into_response();
        }
    }
    Json(json!({"service": crate::login_service::installed()})).into_response()
}

/// Updates nit as `nit update` does, telling every page how it goes, then starts the new nit to
/// take over on the same port and stops this one. A failure leaves this nit running, as it was.
pub(super) async fn update_now(State(d): State<Arc<Daemon>>) -> Response {
    if release::checks_off() {
        return fail(403, "Update checks are off (NIT_NO_UPDATE_CHECK=1).").into_response();
    }
    let Some(latest) = release::newer_release(release::HOUR).await else {
        return fail(409, format!("nit {VERSION} is the latest.")).into_response();
    };
    if d.updater.updating.swap(true, Ordering::SeqCst) {
        return Json(json!({"started": false})).into_response();
    }
    term::log(&format!("↑ Updating to nit {latest}"), &[]);
    d.updater.progress("start", 0, 0);
    tokio::spawn(async move {
        let u = &d.updater;
        let progress = |stage: &str, done, total| u.progress(stage, done, total);
        let started = match release::update_to(&latest, &progress).await {
            Ok(exe) => {
                u.progress("restart", 0, 0);
                start_new(&d, &exe)
            }
            Err(e) => Err(e),
        };
        match started {
            Ok(()) => {
                term::log(
                    &format!("↑ Updated to nit {latest}: the new one takes over"),
                    &[],
                );
                let _ = d.stopping.send(true);
            }
            Err(e) => {
                term::error(&e);
                u.updating.store(false, Ordering::SeqCst);
                let reason = NitError::of(&e).one_line();
                u.failed(&reason);
                upgrade::publish(&nit_app::types::LiveEvent::UpdateFailed { reason }, false);
                // A page that loads later is offered it again.
                upgrade::remember(&offer(&latest));
            }
        }
    });
    Json(json!({"started": true})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nit_installs_an_update_itself_only_when_asked_and_only_a_release_of_its_own() {
        assert!(installs_itself(true, Kind::Binary));
        // Off by default.
        assert!(!installs_itself(false, Kind::Binary));
        // Homebrew owns its copy, and a build from source has no release to fetch.
        assert!(!installs_itself(true, Kind::Brew));
        assert!(!installs_itself(true, Kind::Source));
    }

    #[test]
    fn an_update_under_way_is_one_status_with_one_start() {
        let u = Updater::default();
        let status = || json!(u.status());
        u.progress("start", 0, 0);
        let began = status()["since"].as_i64().unwrap();
        u.progress("download", 5, 10);
        assert_eq!(
            status(),
            json!({"state": "running", "stage": "download", "done": 5, "total": 10, "since": began})
        );
        // It failed: nothing is under way, the reason is kept, and the next one starts its own clock.
        u.failed("No network");
        assert_eq!(status()["state"], "failed");
        assert_eq!(status()["reason"], "No network");
        u.progress("start", 0, 0);
        assert!(status()["since"].as_i64().unwrap() >= began);
        u.ended();
        assert_eq!(status(), serde_json::Value::Null);
        u.took_over();
        assert_eq!(status()["state"], "updated");
        assert_eq!(status()["to"], VERSION);
        // Long after, it is no longer news.
        *lock(&u.status) = Some(UpdateStatus::Updated {
            to: VERSION.into(),
            at: 0,
        });
        assert_eq!(status(), serde_json::Value::Null);
    }

    #[test]
    fn the_new_nit_takes_over_only_while_no_review_has_ai_work_going() {
        assert!(may_switch([false, false]));
        assert!(!may_switch([false, true]));
        // No review open: nothing to interrupt.
        assert!(may_switch([]));
    }
}

#[cfg(test)]
mod about_tests {
    use super::*;

    /// `/api/about`, as Settings' About page reads it.
    #[test]
    fn about_is_this_nit_in_camel_case() {
        let about = AboutNit {
            version: "1.2.0".into(),
            install: Kind::Brew,
            latest: Some("1.3.0".into()),
            auto: false,
            checks: true,
            service: false,
            can_start_at_login: true,
            offer_login: true,
            build: "b".into(),
            update: Some(UpdateStatus::Failed {
                reason: "No network".into(),
                at: 9,
            }),
            notes_from: None,
        };
        assert_eq!(
            json!(about),
            json!({
                "version": "1.2.0", "install": "brew", "latest": "1.3.0", "auto": false,
                "checks": true, "service": false, "canStartAtLogin": true, "offerLogin": true,
                "build": "b", "update": {"state": "failed", "reason": "No network", "at": 9},
                "notesFrom": null,
            })
        );
        for kind in [Kind::Brew, Kind::Binary, Kind::Source] {
            assert_eq!(json!(kind), json!(kind.name()));
        }
    }
}
