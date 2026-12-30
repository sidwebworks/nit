//! Open in nit, in every app's Services menu on a Mac (`desktop/services.rs`), as Settings shows it
//! (Connections): whether nit's app offers it, its shortcut, and the buttons that give it nit's
//! shortcut or open the system's own settings for it. Elsewhere it is never offered.

use serde_json::json;

use crate::server::{fail, ok, ApiResult};

/// `GET /api/services-menu`.
/// What Settings shows: `offered` with nit's app there, the menu item's `title`, its `shortcut`
/// as menus show it (`⌃⌥⌘O`, or null for none) and the one nit `suggests`.
pub async fn status() -> ApiResult {
    #[cfg(target_os = "macos")]
    {
        use crate::desktop::{mac, services};
        let answer = tokio::task::spawn_blocking(|| {
            json!({
                "offered": crate::desktop::installed(),
                "title": services::title(),
                "shortcut": services::shortcut(mac::identity().0).as_deref().map(services::spoken),
                "suggested": services::spoken(services::SHORTCUT),
            })
        })
        .await
        .unwrap_or_else(|_| json!({ "offered": false }));
        ok(answer)
    }
    #[cfg(not(target_os = "macos"))]
    ok(json!({ "offered": false }))
}

/// `POST /api/services-menu/shortcut`: gives Open in nit nit's shortcut, unless another service
/// has it (refused, by that one's name).
pub async fn use_shortcut() -> ApiResult {
    #[cfg(target_os = "macos")]
    {
        use crate::desktop::{mac, services};
        let set = tokio::task::spawn_blocking(|| services::set_shortcut(mac::identity().0))
            .await
            .map_err(|e| fail(500, e.to_string()))?;
        if let Err(e) = set {
            return Err(fail(409, e.to_string()));
        }
        status().await
    }
    #[cfg(not(target_os = "macos"))]
    Err(fail(404, "Open in nit is a Mac's"))
}

/// `POST /api/services-menu/system`: System Settings at the keyboard's shortcuts, where you choose
/// another.
pub async fn system_settings() -> ApiResult {
    #[cfg(target_os = "macos")]
    let _ = tokio::task::spawn_blocking(crate::desktop::services::open_shortcuts).await;
    ok(json!({ "ok": true }))
}
