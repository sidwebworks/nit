//! The licence, as the page shows and changes it, and the daily check that it still stands.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::Daemon;
use crate::server::fail;
use nit_app::license::Edition;
use nit_app::term;

/// The licence as the page shows it (`/api/license`). The key itself never leaves nit.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct LicenseStatus {
    edition: Edition,
    /// The keychain hasn't answered yet (a system prompt is open): `edition` isn't known, ask
    /// again.
    keychain_waiting: bool,
    /// The key on this device.
    key: Option<KeyShown>,
    device: String,
    /// Where Buy goes.
    buy: String,
}

/// An activated key as the page shows it: its last four characters, never the key.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct KeyShown {
    last4: String,
    product: String,
    plan: String,
}

fn license_status_now(d: &Daemon) -> LicenseStatus {
    use nit_app::license;
    LicenseStatus {
        edition: d.license.edition(),
        keychain_waiting: nit_app::keychain::waiting(),
        key: d.license.activation().map(|a| KeyShown {
            last4: license::last4(&a.key),
            product: a.product,
            plan: a.plan,
        }),
        device: license::device_label(),
        buy: license::BUY.to_owned(),
    }
}

/// `license_status_now` off the async threads: its first keychain read can wait on a system
/// prompt.
async fn license_reply(d: Arc<Daemon>) -> Response {
    match tokio::task::spawn_blocking(move || license_status_now(&d)).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => fail(500, e.to_string()).into_response(),
    }
}

/// Which edition this nit is. `?fresh=1` asks Dodo about the key now, not at the next daily
/// check: Settings' Check again, so a subscription renewed a minute ago turns Pro back on at once.
pub(super) async fn license_status(
    State(d): State<Arc<Daemon>>,
    Query(fresh): Query<crate::server::Fresh>,
) -> Response {
    if fresh.asked() {
        d.license.validate(true).await;
    }
    license_reply(d).await
}

#[derive(Deserialize)]
pub(super) struct KeyBody {
    key: String,
}

/// Activates a key from Settings; Dodo's reason when it can't.
pub(super) async fn license_activate(
    State(d): State<Arc<Daemon>>,
    Json(body): Json<KeyBody>,
) -> Response {
    match d.license.activate(&body.key).await {
        Ok(_) => license_reply(d).await,
        Err(e) => fail(400, e.to_string()).into_response(),
    }
}

/// Frees this device's activation from Settings.
pub(super) async fn license_deactivate(State(d): State<Arc<Daemon>>) -> Response {
    match d.license.deactivate().await {
        Ok(()) => license_reply(d).await,
        Err(e) => fail(502, e).into_response(),
    }
}

/// Asks Dodo whether the licence key is still valid when the daemon starts and then each hour,
/// which `validate` turns into at most once a day. Without a key nothing is sent.
pub(super) async fn check_license(license: Arc<nit_app::license::License>) {
    // The first look at the keychain, where waiting on it blocks nothing else; it is cached after.
    let first = Arc::clone(&license);
    let _ = tokio::task::spawn_blocking(move || {
        let _ = first.activation();
        let _ = first.edition();
    })
    .await;
    let mut tick = tokio::time::interval(Duration::from_hours(1));
    loop {
        tick.tick().await;
        if license.validate(false).await == Some(false) {
            term::log(
                &format!(
                    "{} Your nit Pro key is no longer valid, so AI features are off",
                    term::color::yellow("!")
                ),
                &[],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nit_app::license::Locked;
    use serde_json::json;

    /// `/api/license`, as Settings reads it: never the key, only its last four characters.
    #[test]
    fn the_licence_shows_the_keys_last_four_characters_in_camel_case() {
        let status = LicenseStatus {
            edition: Edition::Community(Locked::NoKey),
            keychain_waiting: false,
            key: Some(KeyShown {
                last4: "ab12".into(),
                product: "nit Pro".into(),
                plan: "year".into(),
            }),
            device: "Mac".into(),
            buy: "https://example.com".into(),
        };
        assert_eq!(
            json!(status),
            json!({
                "edition": {"edition": "community", "locked": "no-key"},
                "keychainWaiting": false,
                "key": {"last4": "ab12", "product": "nit Pro", "plan": "year"},
                "device": "Mac", "buy": "https://example.com",
            })
        );
    }
}
