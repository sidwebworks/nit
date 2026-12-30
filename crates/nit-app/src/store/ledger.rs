//! What the API keeps so a request can be asked again safely (`plans/http-api-v1.md`): the
//! answer to each `Idempotency-Key`, and the operations that take a while. Both are nit's own,
//! not one review's.

use rusqlite::{params, OptionalExtension};
use serde_json::Value;

use super::{Store, StoreError};

/// How long an answer is kept for its key, in milliseconds.
pub const KEY_KEPT_MS: i64 = 24 * 60 * 60 * 1000;

/// How many kept answers one reaping removes: a little each time, never a long write.
const REAPED_AT_ONCE: i64 = 100;

/// What a key's record says when a request with it arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// The key is new: it is the caller's now, marked running.
    New,
    /// A request with the key is still running.
    Running,
    /// The key was used for another request.
    Reused,
    /// The answer kept for it.
    Done(Kept),
}

/// An answer kept for a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub(super) const TABLES: &str = "
    create table if not exists idempotency (
        scope text not null,
        key text not null,
        hash text not null,
        state text not null check (state in ('running', 'done')),
        status integer,
        content_type text,
        body blob,
        at integer not null,
        primary key (scope, key)
    );
    create index if not exists idempotency_at on idempotency (at);
    create table if not exists operation (
        id text primary key,
        value text not null,
        running integer not null,
        at integer not null
    );
    create index if not exists operation_at on operation (at);";

impl Store {
    /// Claims `key` for a request to `scope` (the route) whose body hashes to `hash`, or says
    /// what was there. One transaction, so two requests with one key can't both claim it.
    ///
    /// # Errors
    /// On a database error.
    pub fn claim_key(
        &self,
        scope: &str,
        key: &str,
        hash: &str,
        now_ms: i64,
    ) -> Result<Claim, StoreError> {
        let mut db = self.db();
        let claiming = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let found = claiming
            .query_row(
                "select hash, state, status, content_type, body, at from idempotency
                 where scope = ?1 and key = ?2",
                params![scope, key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<u16>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<Vec<u8>>>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()?;
        let claim = match found {
            // Past its time: the key is as good as new.
            Some((.., at)) if now_ms - at > KEY_KEPT_MS => None,
            Some((was, ..)) if was != hash => Some(Claim::Reused),
            Some((_, state, ..)) if state == "running" => Some(Claim::Running),
            Some((_, _, status, content_type, body, _)) => Some(Claim::Done(Kept {
                status: status.unwrap_or(500),
                content_type: content_type.unwrap_or_default(),
                body: body.unwrap_or_default(),
            })),
            None => None,
        };
        if let Some(claim) = claim {
            return Ok(claim);
        }
        claiming.execute(
            "insert or replace into idempotency (scope, key, hash, state, at)
             values (?1, ?2, ?3, 'running', ?4)",
            params![scope, key, hash, now_ms],
        )?;
        claiming.commit()?;
        Ok(Claim::New)
    }

    /// Keeps the answer to the request that claimed `key`.
    ///
    /// # Errors
    /// On a database error.
    pub fn keep_answer(&self, scope: &str, key: &str, kept: &Kept) -> Result<(), StoreError> {
        self.db().execute(
            "update idempotency set state = 'done', status = ?3, content_type = ?4, body = ?5
             where scope = ?1 and key = ?2",
            params![scope, key, kept.status, kept.content_type, kept.body],
        )?;
        Ok(())
    }

    /// Lets go of `key`: its request failed in a way that may not happen again, so asking again
    /// runs it again.
    ///
    /// # Errors
    /// On a database error.
    pub fn release_key(&self, scope: &str, key: &str) -> Result<(), StoreError> {
        self.db().execute(
            "delete from idempotency where scope = ?1 and key = ?2 and state = 'running'",
            params![scope, key],
        )?;
        Ok(())
    }

    /// Gives every key still running `kept` as its answer: their requests were under way when
    /// the nit that ran them stopped, and nobody knows how far they got. Says how many.
    ///
    /// # Errors
    /// On a database error.
    pub fn interrupt_keys(&self, kept: &Kept) -> Result<usize, StoreError> {
        Ok(self.db().execute(
            "update idempotency set state = 'done', status = ?1, content_type = ?2, body = ?3
             where state = 'running'",
            params![kept.status, kept.content_type, kept.body],
        )?)
    }

    /// Removes a few answers kept longer than [`KEY_KEPT_MS`], and operations as old.
    ///
    /// # Errors
    /// On a database error.
    pub fn reap_kept(&self, now_ms: i64) -> Result<(), StoreError> {
        let before = now_ms - KEY_KEPT_MS;
        let db = self.db();
        db.execute(
            "delete from idempotency where rowid in
               (select rowid from idempotency where at < ?1 limit ?2)",
            params![before, REAPED_AT_ONCE],
        )?;
        db.execute(
            "delete from operation where rowid in
               (select rowid from operation where at < ?1 and running = 0 limit ?2)",
            params![before, REAPED_AT_ONCE],
        )?;
        Ok(())
    }

    /// Writes an operation's record whole.
    ///
    /// # Errors
    /// On a database error.
    pub fn put_operation(
        &self,
        id: &str,
        value: &Value,
        running: bool,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.db().execute(
            "insert or replace into operation (id, value, running, at) values (?1, ?2, ?3, ?4)",
            params![id, value.to_string(), running, now_ms],
        )?;
        Ok(())
    }

    /// An operation's record.
    ///
    /// # Errors
    /// On a database error.
    pub fn operation(&self, id: &str) -> Result<Option<Value>, StoreError> {
        let text: Option<String> = self
            .db()
            .query_row("select value from operation where id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
    }

    /// The operations still running: under way when the nit that ran them stopped.
    ///
    /// # Errors
    /// On a database error.
    pub fn running_operations(&self) -> Result<Vec<Value>, StoreError> {
        let db = self.db();
        let mut statement = db.prepare("select value from operation where running = 1")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut all = Vec::new();
        for row in rows {
            if let Ok(value) = serde_json::from_str(&row?) {
                all.push(value);
            }
        }
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(&dir.path().join("nit.db"), "").unwrap();
        (dir, store)
    }

    fn kept(status: u16) -> Kept {
        Kept {
            status,
            content_type: "application/json".into(),
            body: b"{}".to_vec(),
        }
    }

    #[test]
    fn a_key_is_claimed_once_and_then_answers_what_was_kept() {
        let (_dir, store) = store();
        assert_eq!(store.claim_key("POST /a", "k", "h", 0).unwrap(), Claim::New);
        assert_eq!(
            store.claim_key("POST /a", "k", "h", 1).unwrap(),
            Claim::Running
        );
        assert_eq!(
            store.claim_key("POST /a", "k", "other", 1).unwrap(),
            Claim::Reused
        );
        store.keep_answer("POST /a", "k", &kept(201)).unwrap();
        assert_eq!(
            store.claim_key("POST /a", "k", "h", 2).unwrap(),
            Claim::Done(kept(201))
        );
        // Another route's key of the same name is its own.
        assert_eq!(store.claim_key("POST /b", "k", "h", 2).unwrap(), Claim::New);
    }

    #[test]
    fn a_released_key_runs_again_and_an_old_one_is_new() {
        let (_dir, store) = store();
        store.claim_key("s", "k", "h", 0).unwrap();
        store.release_key("s", "k").unwrap();
        assert_eq!(store.claim_key("s", "k", "h", 1).unwrap(), Claim::New);
        store.keep_answer("s", "k", &kept(200)).unwrap();
        assert_eq!(
            store.claim_key("s", "k", "other", KEY_KEPT_MS + 2).unwrap(),
            Claim::New
        );
    }

    #[test]
    fn a_key_running_when_nit_stopped_answers_that() {
        let (_dir, store) = store();
        store.claim_key("s", "k", "h", 0).unwrap();
        assert_eq!(store.interrupt_keys(&kept(500)).unwrap(), 1);
        assert_eq!(
            store.claim_key("s", "k", "h", 1).unwrap(),
            Claim::Done(kept(500))
        );
    }

    #[test]
    fn old_answers_and_ended_operations_are_reaped() {
        let (_dir, store) = store();
        store.claim_key("s", "k", "h", 0).unwrap();
        store.keep_answer("s", "k", &kept(200)).unwrap();
        store
            .put_operation("op_1", &serde_json::json!({"id": "op_1"}), false, 0)
            .unwrap();
        store
            .put_operation("op_2", &serde_json::json!({"id": "op_2"}), true, 0)
            .unwrap();
        store.reap_kept(KEY_KEPT_MS + 1).unwrap();
        assert_eq!(store.claim_key("s", "k", "x", 1).unwrap(), Claim::New);
        assert_eq!(store.operation("op_1").unwrap(), None);
        // A running one is never reaped: it is marked interrupted first.
        assert_eq!(store.running_operations().unwrap().len(), 1);
    }
}
