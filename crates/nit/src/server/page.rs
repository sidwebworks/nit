//! The page: its HTML, its files, and the script that sets the saved settings before first paint.

use axum::body::Body;
use axum::extract::{Query, Request, State};
use axum::http::header;
use axum::response::IntoResponse;
use serde_json::{json, Value};

use super::api::{fail, internal, ok, ApiResult};
use super::state::Shared;
use nit_app::conf::{self, file::ConfigFile};
use nit_app::store::Store;

/// The page, built by Vite and embedded in the binary.
#[derive(rust_embed::Embed)]
#[folder = "../../dist/ui"]
#[exclude = "*.map"]
struct Page;

/// The saved theme, layout and settings, set before first paint so the page never flashes.
#[must_use]
pub fn boot_script(store: &Store) -> String {
    let config = ConfigFile::shared().get().config.clone();
    let inline = |v: &Value| v.to_string().replace('<', "\\u003c");
    format!(
        "window.nitTheme={};window.nitThemes={};window.nitFonts={};window.nitLayout={};window.nitPrefs={};window.nitApp={};window.nitSystem={};{}",
        inline(&conf::page::theme(store.setting("theme"), &config)),
        inline(&json!(nit_app::themes::installed())),
        inline(&json!(nit_app::fonts::installed())),
        inline(&conf::page::layout(store.setting("layout"), &config)),
        // Straight from the struct, so the fields keep the page's order.
        serde_json::to_string(&conf::page::prefs(&config))
            .unwrap_or_else(|_| "null".into())
            .replace('<', "\\u003c"),
        json!(crate::desktop::scheme_if_installed()),
        inline(system()),
        THEME_BOOT
    )
}

/// This nit and the machine it runs on, for a bug report. It comes with the page, so a page whose
/// server has gone still knows them.
fn system() -> &'static Value {
    static SYSTEM: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    SYSTEM.get_or_init(|| {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        let os = if cfg!(target_os = "macos") {
            macos_version(&read("/System/Library/CoreServices/SystemVersion.plist"))
                .map(|v| format!("macOS {v}"))
        } else {
            linux_name(&read("/etc/os-release"))
        };
        json!({
            "version": crate::this_nit::VERSION,
            "os": os.unwrap_or_else(|| std::env::consts::OS.to_owned()),
            "arch": std::env::consts::ARCH,
        })
    })
}

/// "26.3", from macOS's own file about itself.
fn macos_version(plist: &str) -> Option<&str> {
    let after = plist.split_once("<key>ProductVersion</key>")?.1;
    Some(after.split_once("<string>")?.1.split_once("</string>")?.0)
}

/// "Ubuntu 24.04.1 LTS", from `/etc/os-release`.
fn linux_name(release: &str) -> Option<String> {
    let line = release
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))?;
    Some(line.trim_matches('"').to_owned())
}

/// `theme-boot.js`, beside this file: runs inline in the page before first paint, picks the colour scheme
/// and applies the chrome colours saved for the selected theme, so a reload never flashes the
/// default. Plain ES2020, not bundled.
const THEME_BOOT: &str = include_str!("theme-boot.js");

#[derive(serde::Deserialize)]
pub struct Named {
    name: String,
}

/// The colours of a theme your editor has installed, by the name the page was given.
///
/// # Errors
/// 404 when it isn't installed, or its file can't be read.
pub async fn editor_theme(Query(q): Query<Named>) -> ApiResult {
    let name = q.name.clone();
    let theme = tokio::task::spawn_blocking(move || nit_app::themes::read(&name))
        .await
        .map_err(internal)?;
    theme.map_or_else(
        || Err(fail(404, format!("There is no theme called {}", q.name))),
        ok,
    )
}

/// The page and its assets. `/` gets the boot script before first paint.
pub(super) async fn page(State(s): State<Shared>, req: Request<Body>) -> ApiResult {
    let path = req.uri().path();
    if path == "/" {
        return index(&s.store);
    }
    asset(path)
}

/// The page's HTML, with the saved settings set before first paint.
///
/// # Errors
/// When the binary was built without the page.
pub fn index(store: &Store) -> ApiResult {
    html("index.html", store)
}

/// The menu bar panel's page (`menubar.rs`), with the saved theme set before first paint.
///
/// # Errors
/// When the binary was built without the page.
pub fn panel(store: &Store) -> ApiResult {
    html("menubar.html", store)
}

fn html(name: &str, store: &Store) -> ApiResult {
    let html = Page::get(name).ok_or_else(|| fail(404, "not found"))?;
    let html = String::from_utf8_lossy(&html.data).replace(
        "</head>",
        &format!("<script>{}</script></head>", boot_script(store)),
    );
    Ok(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response())
}

/// One of the page's files: scripts, styles, the icon.
///
/// # Errors
/// 404 when there is no such file.
pub fn asset(path: &str) -> ApiResult {
    let name = path.trim_start_matches('/');
    let file = Page::get(name)
        .filter(|_| !path.contains(".."))
        .ok_or_else(|| fail(404, "not found"))?;
    let kind = mime_guess::from_path(name)
        .first_or_octet_stream()
        .to_string();
    let mut response = ([(header::CONTENT_TYPE, kind)], file.data.into_owned()).into_response();
    // Vite's assets carry a content hash: the browser can keep them for good.
    if path.starts_with("/assets/") {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_the_system_as_the_system_names_itself() {
        let plist = "<key>ProductName</key>\n<string>macOS</string>\n\
                     <key>ProductVersion</key>\n\t<string>26.3.1</string>";
        assert_eq!(macos_version(plist), Some("26.3.1"));
        assert_eq!(macos_version(""), None);
        let release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nID=ubuntu";
        assert_eq!(linux_name(release).as_deref(), Some("Ubuntu 24.04.1 LTS"));
        assert_eq!(linux_name("ID=arch"), None);
    }
}
