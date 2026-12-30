//! Work that takes a while and must outlive the page that started it (`plans/http-api-v1.md`):
//! opening a review, opening a link. Each is kept in the store as it goes, so a page that closed
//! or lost its connection reads how it ended at `GET /api/v1/operations/{id}`, and its changes
//! are told on the `operation:{id}` topic of `/api/v1/events`.

use std::future::Future;
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::Daemon;
use crate::server::{fail, internal, ApiError, ApiResult, Problem};
use nit_app::progress::Say;
use nit_app::store::Store;
use nit_app::sync::lock;
use nit_app::types::now_ms;

/// Where an operation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum OperationState {
    Running,
    Succeeded,
    Failed,
}

/// One operation's record, as the store keeps it and the page reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    /// `op_` and a random id.
    pub id: String,
    /// What it does: `open-review` or `open-link`.
    pub kind: String,
    pub state: OperationState,
    /// Each step as it started and ended, in order.
    #[cfg_attr(
        test,
        ts(type = "Array<{ start?: string; done?: string; detail?: string; ms?: number }>")
    )]
    pub steps: Vec<Value>,
    /// What it made, once it succeeded: `{ id }` for a review, `{ id, at }` for a link.
    #[cfg_attr(test, ts(type = "{ id: string; at?: string } | null"))]
    pub result: Option<Value>,
    /// Why it failed, once it did.
    pub problem: Option<Problem>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Operation {
    fn running(&self) -> bool {
        self.state == OperationState::Running
    }
}

/// The operations under way, and who hears them change.
pub struct Operations {
    told: broadcast::Sender<Arc<Operation>>,
}

impl Default for Operations {
    fn default() -> Self {
        Self {
            told: broadcast::channel(256).0,
        }
    }
}

impl Operations {
    /// Every change to any operation, from now on.
    pub fn listen(&self) -> broadcast::Receiver<Arc<Operation>> {
        self.told.subscribe()
    }

    /// Writes `op` and tells whoever listens.
    fn keep(&self, store: &Store, op: &Operation) {
        let value = serde_json::to_value(op).unwrap_or(Value::Null);
        if let Err(e) = store.put_operation(&op.id, &value, op.running(), op.updated_at) {
            nit_app::term::error(&anyhow::anyhow!("an operation wasn't kept: {e}"));
        }
        // Nobody listening is fine.
        let _ = self.told.send(Arc::new(op.clone()));
    }

    /// Starts `work` as an operation of `kind`, and answers its record at once. The work goes on
    /// whatever becomes of the request that started it.
    pub fn start<W, F>(d: &Arc<Daemon>, kind: &str, work: W) -> Operation
    where
        W: FnOnce(Arc<Say>) -> F + Send + 'static,
        F: Future<Output = Result<Value, ApiError>> + Send + 'static,
    {
        let now = now_ms();
        let op = Operation {
            id: format!("op_{}", nit_app::id::new_id()),
            kind: kind.to_owned(),
            state: OperationState::Running,
            steps: Vec::new(),
            result: None,
            problem: None,
            created_at: now,
            updated_at: now,
        };
        d.operations.keep(&d.settings, &op);
        let record = Arc::new(Mutex::new(op.clone()));
        let (daemon, steps) = (Arc::clone(d), Arc::clone(&record));
        let say: Arc<Say> = Arc::new(move |step: Value| {
            let now = {
                let mut op = lock(&steps);
                op.steps.push(step);
                op.updated_at = now_ms();
                op.clone()
            };
            daemon.operations.keep(&daemon.settings, &now);
        });
        let d = Arc::clone(d);
        tokio::spawn(async move {
            let ended = work(say).await;
            let now = {
                let mut op = lock(&record);
                match ended {
                    Ok(result) => {
                        op.state = OperationState::Succeeded;
                        op.result = Some(result);
                    }
                    Err(e) => {
                        op.state = OperationState::Failed;
                        op.problem = Some(e.problem());
                    }
                }
                op.updated_at = now_ms();
                op.clone()
            };
            d.operations.keep(&d.settings, &now);
        });
        op
    }

    /// The operations still running in the store were under way when nit stopped: they failed,
    /// and say so.
    pub fn interrupt(store: &Store) {
        let Ok(running) = store.running_operations() else {
            return;
        };
        for value in running {
            let Ok(mut op) = serde_json::from_value::<Operation>(value) else {
                continue;
            };
            op.state = OperationState::Failed;
            op.problem = Some(
                fail(500, "nit stopped before this was done.")
                    .code("interrupted")
                    .problem(),
            );
            op.updated_at = now_ms();
            let value = serde_json::to_value(&op).unwrap_or(Value::Null);
            let _ = store.put_operation(&op.id, &value, false, op.updated_at);
        }
    }
}

/// An operation as the store has it.
pub fn find(store: &Store, id: &str) -> Result<Option<Operation>, ApiError> {
    let value = store.operation(id).map_err(internal)?;
    Ok(value.and_then(|v| serde_json::from_value(v).ok()))
}

/// `GET /api/v1/operations/{id}`.
pub(super) async fn read(State(d): State<Arc<Daemon>>, UrlPath(id): UrlPath<String>) -> ApiResult {
    match find(&d.settings, &id)? {
        Some(op) => Ok(Json(op).into_response()),
        None => Err(fail(404, "There's no such operation.")),
    }
}

/// The answer to a request that started `op`: `202 Accepted`, where to read it, and the record.
pub(super) fn accepted(op: &Operation) -> Response {
    (
        StatusCode::ACCEPTED,
        [(header::LOCATION, format!("/api/v1/operations/{}", op.id))],
        Json(json!({ "operation": op })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operation_running_when_nit_stopped_failed_as_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(&dir.path().join("nit.db"), "").unwrap();
        let op = Operation {
            id: "op_1".into(),
            kind: "open-review".into(),
            state: OperationState::Running,
            steps: vec![json!({"start": "Fetching"})],
            result: None,
            problem: None,
            created_at: 1,
            updated_at: 1,
        };
        store
            .put_operation(&op.id, &serde_json::to_value(&op).unwrap(), true, 1)
            .unwrap();
        Operations::interrupt(&store);
        let now = find(&store, "op_1").unwrap().unwrap();
        assert_eq!(now.state, OperationState::Failed);
        assert_eq!(now.problem.unwrap().code, "interrupted");
        assert_eq!(now.steps, op.steps);
        assert_eq!(store.running_operations().unwrap().len(), 0);
    }

    #[test]
    fn a_record_reads_as_the_page_reads_it() {
        let op = Operation {
            id: "op_1".into(),
            kind: "open-link".into(),
            state: OperationState::Succeeded,
            steps: vec![],
            result: Some(json!({"id": "abc", "at": "?open=a.ts&line=1"})),
            problem: None,
            created_at: 1,
            updated_at: 2,
        };
        assert_eq!(
            serde_json::to_value(&op).unwrap(),
            json!({
                "id": "op_1", "kind": "open-link", "state": "succeeded", "steps": [],
                "result": {"id": "abc", "at": "?open=a.ts&line=1"}, "problem": null,
                "createdAt": 1, "updatedAt": 2,
            })
        );
    }
}
