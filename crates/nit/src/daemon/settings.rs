//! nit's own settings at nit's own address, so Settings opens with no review: config.toml, your
//! preferences, keys and commands, and what this machine has signed in. What one repository
//! decides (its language servers, its own commands, what co-review learned there) is still asked
//! of a review of it, at `/r/<id>/api/…`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use axum::routing::get;
use axum::Router;

use super::spec::{self, specs};
use super::Daemon;
use crate::server::settings::{self, Scope};
use crate::server::{intel, ok};
use nit_app::license::License;
use nit_app::store::Store;
use nit_repo::git;

/// GitHub's own host, for an account asked of with no repository to say which.
const GITHUB: &str = "github.com";

pub(super) fn routes() -> Router<Arc<Daemon>> {
    settings::routes()
        // No repository to run a language server for: nit's own reading alone.
        .route(
            "/intel/status",
            get(|| async {
                ok(intel::IntelStatus {
                    providers: vec![intel::own_reading()],
                    file: None,
                })
            }),
        )
        .route("/language-servers", get(crate::server::languages::mine))
        .route(
            "/security/scanners",
            get(
                |axum::extract::State(d): axum::extract::State<Arc<Daemon>>| {
                    crate::server::security::listed(Arc::clone(&d.plugins))
                },
            ),
        )
}

impl Scope for Arc<Daemon> {
    fn store(&self) -> &Store {
        &self.settings
    }
    fn license(&self) -> &License {
        &self.license
    }
    fn repo(&self) -> Option<&str> {
        None
    }
    fn root(&self) -> Option<&Path> {
        None
    }
    /// `?repo=`'s (a review's id) when given, else that of the latest review on a forge, else
    /// GitHub's own.
    async fn host(&self, q: &HashMap<String, String>) -> Option<String> {
        if let Some(spec) = q.get("repo").and_then(|id| spec::find(id)) {
            return git::origin(&spec.root).await.map(|r| r.host);
        }
        Some(
            specs()
                .iter()
                .find_map(|s| s.host.clone())
                .unwrap_or_else(|| GITHUB.to_owned()),
        )
    }
}
