//! Updating nit from the page: the offer when a newer version is out, and the update itself.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::{notify, Daemon};
use crate::app::{selfcmd, VERSION};
use crate::server::fail;
use nit_app::term::{self, NitError};
use nit_app::upgrade;

static UPDATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn offer(latest: &str) -> nit_app::types::LiveEvent {
    nit_app::types::LiveEvent::Update {
        current: VERSION.to_owned(),
        latest: latest.to_owned(),
        install: selfcmd::install_kind().to_owned(),
        auto: auto_install(),
    }
}

/// The setting: install a newer nit without being asked (`updates.auto-install`).
fn auto_install() -> bool {
    nit_app::conf::ConfigFile::shared()
        .get()
        .config
        .updates
        .auto_install
}

/// Whether this nit installs a newer one itself: the setting is on, and it is a release that
/// updates itself. Homebrew owns its copy, and a build from source has no release to fetch.
fn installs_itself(setting: bool, install: &str) -> bool {
    setting && install == "binary"
}

/// Whether a staged nit may take over now: no review has an AI job or an apply run going, and no
/// language server is being installed.
fn may_switch(busy: impl IntoIterator<Item = bool>) -> bool {
    !busy.into_iter().any(|busy| busy)
}

/// The version every page has been offered and whether nit said it installs it itself, so each
/// page hears of it once (and once more when the setting changes).
static OFFERED: std::sync::Mutex<Option<(String, bool)>> = std::sync::Mutex::new(None);

/// A release is being fetched to install itself, or waits for nothing to be running.
static INSTALLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How often a staged nit looks whether it may take over, and how long a fetch that failed
/// waits before the next try.
const LOOK_AGAIN: Duration = Duration::from_secs(5);
const TRY_AGAIN: Duration = Duration::from_mins(30);

/// A page that opens has GitHub asked again when the last answer is this old.
const ON_PAGE_OPEN: i64 = 10 * 60 * 1000;

/// Looks for a newer nit (asking GitHub when the last answer is `within` old) and offers it to
/// every page that hasn't heard of it. A failure is silent: the next look is the retry.
async fn check(d: Arc<Daemon>, within: i64) {
    use std::sync::atomic::Ordering;
    let Some(latest) = selfcmd::newer_release(within).await else {
        return;
    };
    if UPDATING.load(Ordering::SeqCst) {
        return;
    }
    let auto = auto_install();
    {
        let mut offered = nit_app::sync::lock(&OFFERED);
        let now = (latest.clone(), auto);
        if offered.as_ref() != Some(&now) {
            upgrade::publish(&offer(&latest), true);
            *offered = Some(now);
        }
    }
    // A nit built from source is someone working on nit, who is told in the page alone.
    if selfcmd::install_kind() != "source" {
        d.notify(&notify::Note {
            kind: notify::Kind::Update,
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
    if installs_itself(auto, selfcmd::install_kind()) && !INSTALLING.swap(true, Ordering::SeqCst) {
        tokio::spawn(install_when_idle(Arc::clone(&d), latest.clone()));
    }
}

/// Fetches and checks `version` in the background, waits until no review has AI work going,
/// then switches to it: the new nit takes over on the same port and every page loads again
/// onto it. Turning the setting off, or updating by hand meanwhile, drops it. A fetch that fails
/// is said once in the log and tried again later.
async fn install_when_idle(d: Arc<Daemon>, version: String) {
    use std::sync::atomic::Ordering;
    let version = &version;
    let staged = match selfcmd::stage(version, &|_, _, _| {}).await {
        Ok(staged) => staged,
        Err(e) => {
            term::error(&e);
            tokio::time::sleep(TRY_AGAIN).await;
            INSTALLING.store(false, Ordering::SeqCst);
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
        if !auto_install() || UPDATING.load(Ordering::SeqCst) {
            break;
        }
        let busy = d.open_reviews().into_iter().map(|o| o.state.agent.busy());
        if !may_switch(busy.chain([nit_lsp::installing()])) || UPDATING.swap(true, Ordering::SeqCst)
        {
            continue;
        }
        progress("restart", 0, 0);
        match selfcmd::switch_to(&staged).and_then(|exe| start_new(&d, &exe)) {
            Ok(()) => {
                term::log(
                    &format!("↑ Updated to nit {version}: the new one takes over"),
                    &[],
                );
                let _ = d.stopping.send(true);
            }
            Err(e) => {
                term::error(&e);
                UPDATING.store(false, Ordering::SeqCst);
                ended();
                upgrade::remember(&offer(version));
            }
        }
        INSTALLING.store(false, Ordering::SeqCst);
        return;
    }
    selfcmd::discard(&staged);
    INSTALLING.store(false, Ordering::SeqCst);
}

/// The one account of nit's own update, for every page of every review and the Launchpad:
/// nothing (`null`), an update under way (`running`, with its step and when it began), why the
/// last one didn't happen (`failed`), or that this nit took over from an older one (`updated`).
/// A page reads it as it loads (`/api/about`) and hears each step after; none keeps a state of
/// its own.
static STATUS: std::sync::Mutex<serde_json::Value> = std::sync::Mutex::new(serde_json::Value::Null);

/// How long an update's end is said, done or failed: long enough for every open page to hear
/// it (one with no live connection asks every two seconds), not so long that a tab opened
/// later is told of an update it never saw.
const SAID_FOR: i64 = 2 * 60 * 1000;

fn status() -> serde_json::Value {
    let mut status = nit_app::sync::lock(&STATUS);
    if status["state"] != "running"
        && !status.is_null()
        && nit_app::types::now_ms() - status["at"].as_i64().unwrap_or(0) > SAID_FOR
    {
        *status = serde_json::Value::Null;
    }
    status.clone()
}

/// This nit was started to take over from an older one: each open page says so once.
pub(super) fn took_over() {
    *nit_app::sync::lock(&STATUS) =
        json!({"state": "updated", "to": VERSION, "at": nit_app::types::now_ms()});
}

/// Tells every page how an update is going, and keeps it for a page that asks later.
fn progress(stage: &str, done: u64, total: u64) {
    let since = {
        let mut status = nit_app::sync::lock(&STATUS);
        let since = status["since"]
            .as_i64()
            .filter(|_| status["state"] == "running")
            .unwrap_or_else(nit_app::types::now_ms);
        *status = json!({"state": "running", "stage": stage, "done": done, "total": total, "since": since});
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
fn ended() {
    *nit_app::sync::lock(&STATUS) = serde_json::Value::Null;
}

/// The update a page asked for didn't happen, and why: for a page that hears nothing live.
fn failed(reason: &str) {
    *nit_app::sync::lock(&STATUS) =
        json!({"state": "failed", "reason": reason, "at": nit_app::types::now_ms()});
}

/// Starts the newly installed nit, which waits for this one to stop and takes its place: on the
/// same port, and a login service again if this one is.
fn start_new(d: &Daemon, exe: &std::path::Path) -> anyhow::Result<()> {
    let mut args = vec!["daemon", "--takeover"];
    if d.service() {
        args.push("--service");
    }
    crate::client::start(exe, &args).map_err(|e| {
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
    if selfcmd::checks_off() {
        return;
    }
    check(Arc::clone(&d), 0).await;
    let mut tick = tokio::time::interval(Duration::from_mins(1));
    tick.tick().await;
    loop {
        tick.tick().await;
        check(Arc::clone(&d), selfcmd::HOUR).await;
    }
}

/// A page was opened: the moment someone is there to tell, so look now rather than within the
/// hour (unless GitHub was asked in the last ten minutes).
pub(super) fn page_opened(d: &Arc<Daemon>) {
    if !selfcmd::checks_off() {
        tokio::spawn(check(Arc::clone(d), ON_PAGE_OPEN));
    }
}

/// What Settings' About page shows: this nit, how it was installed, a newer release when the
/// last check found one (`?check` asks GitHub now), and whether it starts at login.
pub(super) async fn about(
    State(d): State<Arc<Daemon>>,
    uri: axum::http::Uri,
) -> Json<serde_json::Value> {
    let within = if uri.query() == Some("check") {
        0
    } else {
        selfcmd::HOUR
    };
    let newer = selfcmd::newer_release(within).await;
    Json(json!({
        "version": VERSION,
        "install": selfcmd::install_kind(),
        "latest": newer,
        "build": crate::daemon::build(),
        "update": status(),
        "auto": auto_install(),
        "checks": !selfcmd::checks_off(),
        "service": crate::client::service_installed(),
        "offerLogin": offers_login(&d),
        // What changed since the notes last shown, when they haven't been yet.
        "notesFrom": crate::app::changes::unseen(&d.settings),
    }))
}

/// Whether starting at login was offered (or turned on or off) before: it is offered once.
const LOGIN_OFFERED: &str = "login-offered";

/// Whether to offer starting at login now: once you have reviewed something, where nit can do it.
fn offers_login(d: &Daemon) -> bool {
    !crate::client::service_installed()
        && !super::second_copy()
        && (cfg!(target_os = "macos") || std::path::Path::new("/run/systemd/system").exists())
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
    match crate::client::set_login_service(on).await {
        Ok(()) => {
            d.set_service(on);
            login_answered(&d);
        }
        Err(e) => {
            return fail(500, format!("Couldn't change start at login: {e}")).into_response();
        }
    }
    Json(json!({"service": crate::client::service_installed()})).into_response()
}

/// An explained failure in one line, for the page. A long detail (a checksum, say) stays in the
/// log.
pub(super) fn reason(e: &anyhow::Error) -> String {
    match e.downcast_ref::<NitError>() {
        Some(n) => [
            Some(n.title.clone()),
            n.detail.clone().filter(|d| d.len() <= 100),
            n.hint.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(". ")
        .replace("..", "."),
        None => e.to_string(),
    }
}

/// Updates nit as `nit update` does, telling every page how it goes, then starts the new nit to
/// take over on the same port and stops this one. A failure leaves this nit running, as it was.
pub(super) async fn update_now(State(d): State<Arc<Daemon>>) -> Response {
    use std::sync::atomic::Ordering;
    if selfcmd::checks_off() {
        return fail(403, "Update checks are off (NIT_NO_UPDATE_CHECK=1).").into_response();
    }
    let Some(latest) = selfcmd::newer_release(selfcmd::HOUR).await else {
        return fail(409, format!("nit {VERSION} is the latest.")).into_response();
    };
    if UPDATING.swap(true, Ordering::SeqCst) {
        return Json(json!({"started": false})).into_response();
    }
    term::log(&format!("↑ Updating to nit {latest}"), &[]);
    progress("start", 0, 0);
    tokio::spawn(async move {
        let started = match selfcmd::update_to(&latest, &progress).await {
            Ok(exe) => {
                progress("restart", 0, 0);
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
                UPDATING.store(false, Ordering::SeqCst);
                failed(&reason(&e));
                upgrade::publish(
                    &nit_app::types::LiveEvent::UpdateFailed { reason: reason(&e) },
                    false,
                );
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
        assert!(installs_itself(true, "binary"));
        // Off by default.
        assert!(!installs_itself(false, "binary"));
        // Homebrew owns its copy, and a build from source has no release to fetch.
        assert!(!installs_itself(true, "brew"));
        assert!(!installs_itself(true, "source"));
    }

    #[test]
    fn an_update_under_way_is_one_status_with_one_start() {
        progress("start", 0, 0);
        let began = status()["since"].as_i64().unwrap();
        progress("download", 5, 10);
        assert_eq!(
            status(),
            json!({"state": "running", "stage": "download", "done": 5, "total": 10, "since": began})
        );
        // It failed: nothing is under way, the reason is kept, and the next one starts its own clock.
        failed("No network");
        assert_eq!(status()["state"], "failed");
        assert_eq!(status()["reason"], "No network");
        progress("start", 0, 0);
        assert!(status()["since"].as_i64().unwrap() >= began);
        ended();
        assert_eq!(status(), serde_json::Value::Null);
        took_over();
        assert_eq!(status()["state"], "updated");
        assert_eq!(status()["to"], VERSION);
        // Long after, it is no longer news.
        nit_app::sync::lock(&STATUS)["at"] = json!(0);
        assert_eq!(status(), serde_json::Value::Null);
    }

    #[test]
    fn the_new_nit_takes_over_only_while_no_review_has_ai_work_going() {
        assert!(may_switch([false, false]));
        assert!(!may_switch([false, true]));
        // No review open: nothing to interrupt.
        assert!(may_switch([]));
    }

    #[test]
    fn a_failed_update_reads_as_one_line_without_a_long_detail() {
        let short = anyhow::Error::from(NitError::new(
            "Homebrew couldn't upgrade nit",
            Some("no such tap".into()),
            Some("Try it yourself: brew upgrade sidwebworks/tap/nit".into()),
        ));
        assert_eq!(
            reason(&short),
            "Homebrew couldn't upgrade nit. no such tap. Try it yourself: brew upgrade sidwebworks/tap/nit"
        );
        let long = anyhow::Error::from(NitError::new(
            "The download didn't match its checksum",
            Some("x".repeat(140)),
            Some("Try again.".into()),
        ));
        assert_eq!(
            reason(&long),
            "The download didn't match its checksum. Try again."
        );
    }
}
