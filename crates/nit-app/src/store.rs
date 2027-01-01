//! All of one review's state in nit's `SQLite` database: the same file and tables the earlier,
//! Bun-based nit used, so existing drafts, viewed files and settings carry over.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::types::{AgentRun, AskThread, DismissReason, Draft, Proposal, Side};

mod ledger;
pub use ledger::{Claim, Kept, KEY_KEPT_MS};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("nit's database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("nit's data folder: {0}")]
    Io(#[from] std::io::Error),
}

/// Where nit keeps its data: `NIT_DATA_DIR`, else `$XDG_DATA_HOME/nit`, else `~/.local/share/nit`.
#[must_use]
pub fn data_dir() -> PathBuf {
    crate::env::own_data_dir().unwrap_or_else(|| crate::env::data_home().join("nit"))
}

/// nit's data folder, made when it isn't there, and yours alone: your drafts, the text of files
/// you viewed and this install's secret are in it, and no other account on the machine reads
/// them.
///
/// # Errors
/// When the folder can't be made or its permissions set.
pub fn private_data_dir() -> std::io::Result<PathBuf> {
    let dir = data_dir();
    make_private(&dir)?;
    Ok(dir)
}

/// Makes `dir`, yours alone.
///
/// # Errors
/// As [`private_data_dir`].
pub fn make_private(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[must_use]
pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_default(PathBuf::from)
}

/// How many tool answers nit keeps for one repository: the most recently used.
const FACTS_KEPT: usize = 200;

/// The longest answer kept, in bytes of JSON: a longer one is worked out again.
const MOST_FACT: usize = 512 * 1024;

/// How many programs an agent ran nit keeps for one repository: the newest.
const EXECUTIONS_KEPT: usize = 100;

/// How many outcomes of proposals nit remembers for one repository: the newest.
const OUTCOMES_KEPT: usize = 500;

/// What the reviewer did with a proposed comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// Taken as it was written.
    Accepted,
    /// Taken, with its words changed.
    Edited,
    /// Dismissed, and why when the reviewer said.
    Dismissed(Option<DismissReason>),
}

impl Fate {
    /// As the store keeps it: the fate, and the reason of a dismissal.
    fn words(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Accepted => ("accepted", None),
            Self::Edited => ("edited", None),
            Self::Dismissed(reason) => ("dismissed", reason.map(DismissReason::word)),
        }
    }

    fn from_words(fate: &str, reason: Option<&str>) -> Self {
        match fate {
            "accepted" => Self::Accepted,
            "edited" => Self::Edited,
            _ => Self::Dismissed(reason.and_then(DismissReason::named)),
        }
    }
}

/// What became of one proposed comment, by the kind of finding it was: what later co-reviews of
/// the repository learn from. A proposal has one outcome, its latest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The draft the proposal was.
    pub draft: String,
    pub fate: Fate,
    /// The body's label: `blocking`, `issue`, `suggestion`, `question` or `nit`.
    pub label: String,
    /// The proposal's severity: `important` or `nit`.
    pub severity: String,
    /// The body's first sentence, short.
    pub gist: String,
    /// The file's extension, as `.ts`, or its name when it has none.
    pub file_kind: String,
    /// When, in milliseconds.
    pub at: i64,
}

/// One review's view of the database. Settings are shared by every review.
pub struct Store {
    db: Mutex<Connection>,
    review: String,
}

/// A viewed file: the hash of its diff when marked (none for rows from before hashes were kept).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewed {
    pub path: String,
    pub hash: Option<String>,
}

/// How long a write waits for another connection's, in milliseconds.
const BUSY: u32 = 3000;

/// Puts the database in write-ahead mode. A new one is changed over by its first connection, and
/// `SQLite` doesn't wait for that as it does for a write: another opening it then is told at once
/// that it is locked, so it is tried again here for as long.
fn write_ahead(db: &Connection) -> rusqlite::Result<()> {
    let until = Instant::now() + Duration::from_millis(BUSY.into());
    loop {
        match db.pragma_update(None, "journal_mode", "WAL") {
            Err(e)
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                    && Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            done => return done,
        }
    }
}

/// What nit before outcomes remembered, dismissals alone, moved into `outcome` as dismissals with
/// no reason. At every open, so the rows an older nit still running writes move too; in one
/// transaction, so two nits opening at once don't move them twice.
fn move_dismissals(db: &mut Connection) -> rusqlite::Result<()> {
    let any: bool = db.query_row("select exists (select 1 from dismissal)", [], |row| {
        row.get(0)
    })?;
    if !any {
        return Ok(());
    }
    let moving = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    moving.execute_batch(
        "insert into outcome (draft, repo, fate, reason, label, severity, gist, file_kind, at)
           select 'dismissal-' || lower(hex(randomblob(8))), repo, 'dismissed', null, label, severity, gist, file_kind, at
           from dismissal;
         delete from dismissal;",
    )?;
    moving.commit()
}

impl Store {
    /// # Errors
    /// When the data folder or the database cannot be opened.
    pub fn open(review: &str) -> Result<Self, StoreError> {
        Self::at(&private_data_dir()?.join("nit.db"), review)
    }

    /// # Errors
    /// When the database cannot be opened or migrated.
    pub fn at(file: &std::path::Path, review: &str) -> Result<Self, StoreError> {
        let mut db = Connection::open(file)?;
        db.pragma_update(None, "busy_timeout", BUSY)?;
        write_ahead(&db)?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        // A small database read often: map it rather than copy pages per read, and keep temporary
        // tables off the disk. Neither changes what is written.
        let _ = db.pragma_update(None, "mmap_size", 64 * 1024 * 1024i64);
        let _ = db.pragma_update(None, "temp_store", 2i64);
        db.execute_batch(
            "create table if not exists draft (
                id text primary key,
                review text not null,
                path text not null,
                side text not null check (side in ('additions', 'deletions')),
                start_line integer not null,
                end_line integer not null,
                body text not null,
                suggestion text,
                anchor text not null,
                reply_to text,
                created_at integer not null,
                updated_at integer not null
            );
            create index if not exists draft_review on draft (review);
            create table if not exists viewed (
                review text not null,
                path text not null,
                primary key (review, path)
            );
            create table if not exists setting (key text primary key, value text not null);
            create table if not exists ask_thread (
                review text not null,
                id text not null,
                value text not null,
                updated_at integer not null,
                primary key (review, id)
            );
            create table if not exists agent_run (review text primary key, value text not null);
            create table if not exists outcome (
                draft text primary key,
                repo text not null,
                fate text not null,
                reason text,
                label text not null,
                severity text not null,
                gist text not null,
                file_kind text not null,
                at integer not null
            );
            create index if not exists outcome_repo on outcome (repo, at);
            create table if not exists dismissal (
                repo text not null,
                label text not null,
                severity text not null,
                gist text not null,
                file_kind text not null,
                at integer not null
            );
            create index if not exists dismissal_repo on dismissal (repo, at);
            create table if not exists fact (
                repo text not null,
                key text not null,
                value text not null,
                at integer not null,
                primary key (repo, key)
            );
            create index if not exists fact_repo on fact (repo, at);
            create table if not exists execution (
                repo text not null,
                value text not null,
                at integer not null
            );
            create index if not exists execution_repo on execution (repo, at);",
        )?;
        db.execute_batch(ledger::TABLES)?;
        // Databases from before these columns existed get them once.
        for (table, column) in [
            ("draft", "reply_to"),
            ("draft", "proposal"),
            ("draft", "was_proposal"),
            ("draft", "replies"),
            ("viewed", "hash"),
            ("viewed", "content"),
        ] {
            let has: bool = db.query_row(
                &format!("select count(*) > 0 from pragma_table_info('{table}') where name = ?1"),
                [column],
                |row| row.get(0),
            )?;
            if !has {
                // Another nit opening the same database may add it first: it is there either way.
                match db.execute_batch(&format!("alter table {table} add column {column} text")) {
                    Err(rusqlite::Error::SqliteFailure(_, Some(why)))
                        if why.starts_with("duplicate column name") => {}
                    added => added?,
                }
            }
        }
        move_dismissals(&mut db)?;
        Ok(Self {
            db: Mutex::new(db),
            review: review.to_owned(),
        })
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        // A connection is still usable after a panic elsewhere.
        crate::sync::lock(&self.db)
    }

    /// How many comments each review has that are not yet posted: the reviewer's own, with
    /// something in them. For the Launchpad, which lists every review.
    ///
    /// # Errors
    /// On a database error.
    pub fn unposted(&self) -> Result<HashMap<String, usize>, StoreError> {
        let db = self.db();
        let mut statement = db.prepare(
            "select review, count(*) from draft
             where proposal is null and (trim(body) != '' or suggestion is not null)
             group by review",
        )?;
        let rows = statement.query_map([], |row| {
            let count: i64 = row.get(1)?;
            let count = usize::try_from(count)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, count))?;
            Ok((row.get(0)?, count))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// # Errors
    /// On a database error.
    pub fn drafts(&self) -> Result<Vec<Draft>, StoreError> {
        let db = self.db();
        let mut query = db.prepare_cached(&format!(
            "select {DRAFT_COLUMNS} from draft where review = ?1 order by path, start_line"
        ))?;
        let rows = query.query_map([&self.review], to_draft)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// # Errors
    /// On a database error.
    pub fn draft(&self, id: &str) -> Result<Option<Draft>, StoreError> {
        let db = self.db();
        let mut query = db.prepare_cached(&format!(
            "select {DRAFT_COLUMNS} from draft where review = ?1 and id = ?2"
        ))?;
        Ok(query.query_row([&self.review, id], to_draft).optional()?)
    }

    /// The co-review's proposal a draft is, or was before the reviewer accepted it.
    ///
    /// # Errors
    /// On a database error.
    pub fn proposal(&self, id: &str) -> Result<Option<Proposal>, StoreError> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "select coalesce(proposal, was_proposal) from draft where review = ?1 and id = ?2",
        )?;
        let found: Option<Option<String>> = query
            .query_row([&self.review, id], |row| row.get(0))
            .optional()?;
        Ok(found.flatten().and_then(|p| serde_json::from_str(&p).ok()))
    }

    /// # Errors
    /// On a database error.
    pub fn save_draft(&self, d: &Draft) -> Result<(), StoreError> {
        let anchor = serde_json::to_string(&d.anchor).unwrap_or_else(|_| "[]".into());
        let proposal = d
            .proposal
            .as_ref()
            .and_then(|p| serde_json::to_string(p).ok());
        let replies = (!d.replies.is_empty())
            .then(|| serde_json::to_string(&d.replies).ok())
            .flatten();
        let side = match d.side {
            Side::Additions => "additions",
            Side::Deletions => "deletions",
        };
        self.db().execute(
            "insert into draft (id, review, path, side, start_line, end_line, body, suggestion, anchor, reply_to, proposal, was_proposal, created_at, updated_at, replies)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?13, ?14)
             on conflict (id) do update set body = excluded.body, suggestion = excluded.suggestion, replies = excluded.replies,
               start_line = excluded.start_line, end_line = excluded.end_line, side = excluded.side,
               anchor = excluded.anchor, proposal = excluded.proposal, updated_at = excluded.updated_at,
               was_proposal = coalesce(excluded.proposal, draft.proposal, draft.was_proposal)
             where draft.review = excluded.review",
            params![
                d.id, self.review, d.path, side, d.start, d.end, d.body, d.suggestion, anchor, d.reply_to, proposal,
                d.created_at, d.updated_at, replies
            ],
        )?;
        Ok(())
    }

    /// # Errors
    /// On a database error.
    pub fn delete_draft(&self, id: &str) -> Result<(), StoreError> {
        self.db().execute(
            "delete from draft where review = ?1 and id = ?2",
            [&self.review, id],
        )?;
        Ok(())
    }

    /// # Errors
    /// On a database error.
    pub fn agent_run(&self) -> Result<Option<AgentRun>, StoreError> {
        let value: Option<String> = self
            .db()
            .query_row(
                "select value from agent_run where review = ?1",
                [&self.review],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.and_then(|v| serde_json::from_str(&v).ok()))
    }

    /// # Errors
    /// On a database error.
    pub fn set_agent_run(&self, run: &AgentRun) -> Result<(), StoreError> {
        let value = serde_json::to_string(run).unwrap_or_default();
        self.db().execute(
            "insert into agent_run (review, value) values (?1, ?2) on conflict (review) do update set value = excluded.value",
            [&self.review, &value],
        )?;
        Ok(())
    }

    /// Goes up whenever another connection (another nit) commits: how one nit hears another's
    /// settings.
    #[must_use]
    pub fn data_version(&self) -> i64 {
        self.db()
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .unwrap_or(0)
    }

    /// A setting by key (theme, layout, prefs, a review's reading guide); `Null` when unset.
    #[must_use]
    pub fn setting(&self, key: &str) -> Value {
        let value: Option<String> = self
            .db()
            .query_row("select value from setting where key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .ok()
            .flatten();
        value
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or(Value::Null)
    }

    /// # Errors
    /// On a database error.
    pub fn set_setting(&self, key: &str, value: &Value) -> Result<(), StoreError> {
        self.db().execute(
            "insert into setting (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value",
            [key, &value.to_string()],
        )?;
        Ok(())
    }

    /// # Errors
    /// On a database error.
    pub fn asks(&self) -> Result<Vec<AskThread>, StoreError> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "select value from ask_thread where review = ?1 order by updated_at desc",
        )?;
        let rows = query.query_map([&self.review], |row| row.get::<_, String>(0))?;
        let mut asks = Vec::new();
        for row in rows {
            // A row this version cannot read is skipped, not fatal.
            if let Ok(thread) = serde_json::from_str(&row?) {
                asks.push(thread);
            }
        }
        Ok(asks)
    }

    /// # Errors
    /// On a database error.
    pub fn save_ask(&self, t: &AskThread) -> Result<(), StoreError> {
        let value = serde_json::to_string(t).unwrap_or_default();
        self.db().execute(
            "insert into ask_thread (review, id, value, updated_at) values (?1, ?2, ?3, ?4)
             on conflict (review, id) do update set value = excluded.value, updated_at = excluded.updated_at",
            params![self.review, t.id, value, t.updated_at],
        )?;
        Ok(())
    }

    /// # Errors
    /// On a database error.
    pub fn delete_ask(&self, id: &str) -> Result<(), StoreError> {
        self.db().execute(
            "delete from ask_thread where review = ?1 and id = ?2",
            [&self.review, id],
        )?;
        Ok(())
    }

    /// # Errors
    /// On a database error.
    pub fn viewed(&self) -> Result<Vec<Viewed>, StoreError> {
        let db = self.db();
        let mut query = db.prepare_cached("select path, hash from viewed where review = ?1")?;
        let rows = query.query_map([&self.review], |row| {
            Ok(Viewed {
                path: row.get(0)?,
                hash: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The files each review has marked viewed. For the Launchpad, which lists every review.
    ///
    /// # Errors
    /// On a database error.
    pub fn viewed_by_review(&self) -> Result<HashMap<String, Vec<Viewed>>, StoreError> {
        let db = self.db();
        let mut query = db.prepare_cached("select review, path, hash from viewed")?;
        let rows = query.query_map([], |row| {
            let viewed = Viewed {
                path: row.get(1)?,
                hash: row.get(2)?,
            };
            Ok((row.get::<_, String>(0)?, viewed))
        })?;
        let mut by_review: HashMap<String, Vec<Viewed>> = HashMap::new();
        for row in rows {
            let (review, viewed) = row?;
            by_review.entry(review).or_default().push(viewed);
        }
        Ok(by_review)
    }

    /// The file's text when it was marked viewed, if kept.
    #[must_use]
    pub fn viewed_text(&self, path: &str) -> Option<String> {
        self.db()
            .query_row(
                "select content from viewed where review = ?1 and path = ?2",
                [&self.review, path],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    /// # Errors
    /// On a database error.
    pub fn set_viewed(
        &self,
        path: &str,
        viewed: bool,
        hash: Option<&str>,
        content: Option<&str>,
    ) -> Result<(), StoreError> {
        if viewed {
            self.db().execute(
                "insert into viewed (review, path, hash, content) values (?1, ?2, ?3, ?4)
                 on conflict (review, path) do update set hash = excluded.hash, content = excluded.content",
                params![self.review, path, hash, content],
            )?;
        } else {
            self.db().execute(
                "delete from viewed where review = ?1 and path = ?2",
                [&self.review, path],
            )?;
        }
        Ok(())
    }

    /// Remembers what became of a proposal in the repository `repo`, in place of what was
    /// remembered of it before, keeping the repository's newest [`OUTCOMES_KEPT`].
    ///
    /// # Errors
    /// On a database error.
    pub fn record_outcome(&self, repo: &str, o: &Outcome) -> Result<(), StoreError> {
        let (fate, reason) = o.fate.words();
        let db = self.db();
        db.execute(
            "insert into outcome (draft, repo, fate, reason, label, severity, gist, file_kind, at)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             on conflict (draft) do update set repo = excluded.repo, fate = excluded.fate,
               reason = excluded.reason, label = excluded.label, severity = excluded.severity,
               gist = excluded.gist, file_kind = excluded.file_kind, at = excluded.at",
            params![
                o.draft,
                repo,
                fate,
                reason,
                o.label,
                o.severity,
                o.gist,
                o.file_kind,
                o.at
            ],
        )?;
        db.execute(
            "delete from outcome where repo = ?1 and rowid not in
               (select rowid from outcome where repo = ?1 order by at desc, rowid desc limit ?2)",
            params![repo, i64::try_from(OUTCOMES_KEPT).unwrap_or(0)],
        )?;
        Ok(())
    }

    /// Forgets what became of the proposal `draft`: it waits for the reviewer again.
    ///
    /// # Errors
    /// On a database error.
    pub fn forget_outcome(&self, draft: &str) -> Result<(), StoreError> {
        self.db()
            .execute("delete from outcome where draft = ?1", [draft])?;
        Ok(())
    }

    /// The repository's remembered outcomes, newest first.
    ///
    /// # Errors
    /// On a database error.
    pub fn outcomes(&self, repo: &str) -> Result<Vec<Outcome>, StoreError> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "select draft, fate, reason, label, severity, gist, file_kind, at from outcome
             where repo = ?1 order by at desc, rowid desc",
        )?;
        let rows = query.query_map([repo], |row| {
            let fate: String = row.get(1)?;
            let reason: Option<String> = row.get(2)?;
            Ok(Outcome {
                draft: row.get(0)?,
                fate: Fate::from_words(&fate, reason.as_deref()),
                label: row.get(3)?,
                severity: row.get(4)?,
                gist: row.get(5)?,
                file_kind: row.get(6)?,
                at: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Forgets every outcome remembered for the repository.
    ///
    /// # Errors
    /// On a database error.
    pub fn forget_outcomes(&self, repo: &str) -> Result<(), StoreError> {
        self.db()
            .execute("delete from outcome where repo = ?1", [repo])?;
        Ok(())
    }

    /// Forgets the repository's dismissals of one group of findings. What was accepted stays:
    /// it is what says findings like them are wanted.
    ///
    /// # Errors
    /// On a database error.
    pub fn forget_dismissals(&self, repo: &str, group: &FindingGroup) -> Result<(), StoreError> {
        self.db().execute(
            "delete from outcome where repo = ?1 and fate = 'dismissed'
               and label = ?2 and severity = ?3 and file_kind = ?4",
            params![repo, group.label, group.severity, group.file_kind],
        )?;
        Ok(())
    }
}

/// The context store: what the agents' tools answered, kept by everything the answer rests on,
/// and the programs agents ran over the tools. Both are the repository's, on this machine.
impl Store {
    /// The answer kept under `key`, marked used now so it is kept longest.
    ///
    /// # Errors
    /// On a database error.
    pub fn fact(&self, repo: &str, key: &str, now: i64) -> Result<Option<Value>, StoreError> {
        let db = self.db();
        let value: Option<String> = db
            .query_row(
                "update fact set at = ?3 where repo = ?1 and key = ?2 returning value",
                params![repo, key, now],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.and_then(|v| serde_json::from_str(&v).ok()))
    }

    /// Keeps `answer` under `key`; the least recently used go past [`FACTS_KEPT`]. An answer
    /// longer than [`MOST_FACT`] isn't kept.
    ///
    /// # Errors
    /// On a database error.
    pub fn keep_fact(
        &self,
        repo: &str,
        key: &str,
        answer: &Value,
        now: i64,
    ) -> Result<(), StoreError> {
        let value = answer.to_string();
        if value.len() > MOST_FACT {
            return Ok(());
        }
        let db = self.db();
        db.execute(
            "insert into fact (repo, key, value, at) values (?1, ?2, ?3, ?4)
             on conflict (repo, key) do update set value = excluded.value, at = excluded.at",
            params![repo, key, value, now],
        )?;
        db.execute(
            "delete from fact where repo = ?1 and rowid not in
               (select rowid from fact where repo = ?1 order by at desc, rowid desc limit ?2)",
            params![repo, i64::try_from(FACTS_KEPT).unwrap_or(0)],
        )?;
        Ok(())
    }

    /// How many answers are kept for the repository, and their bytes.
    ///
    /// # Errors
    /// On a database error.
    pub fn facts_kept(&self, repo: &str) -> Result<(usize, usize), StoreError> {
        let (count, bytes): (i64, i64) = self.db().query_row(
            "select count(*), coalesce(sum(length(value)), 0) from fact where repo = ?1",
            [repo],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok((
            usize::try_from(count).unwrap_or(0),
            usize::try_from(bytes).unwrap_or(0),
        ))
    }

    /// Forgets every answer kept for the repository: the next call works each out again.
    ///
    /// # Errors
    /// On a database error.
    pub fn forget_facts(&self, repo: &str) -> Result<(), StoreError> {
        self.db()
            .execute("delete from fact where repo = ?1", [repo])?;
        Ok(())
    }

    /// Keeps a program an agent ran; the oldest go past [`EXECUTIONS_KEPT`].
    ///
    /// # Errors
    /// On a database error.
    pub fn record_execution(&self, repo: &str, run: &Value, now: i64) -> Result<(), StoreError> {
        let db = self.db();
        db.execute(
            "insert into execution (repo, value, at) values (?1, ?2, ?3)",
            params![repo, run.to_string(), now],
        )?;
        db.execute(
            "delete from execution where repo = ?1 and rowid not in
               (select rowid from execution where repo = ?1 order by at desc, rowid desc limit ?2)",
            params![repo, i64::try_from(EXECUTIONS_KEPT).unwrap_or(0)],
        )?;
        Ok(())
    }

    /// The programs agents ran in the repository, newest first, each with when (`at`, in ms).
    ///
    /// # Errors
    /// On a database error.
    pub fn executions(&self, repo: &str) -> Result<Vec<Value>, StoreError> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "select value, at from execution where repo = ?1 order by at desc, rowid desc",
        )?;
        let rows = query.query_map([repo], |row| {
            let value: String = row.get(0)?;
            let at: i64 = row.get(1)?;
            Ok((value, at))
        })?;
        let mut runs = Vec::new();
        for row in rows {
            let (value, at) = row?;
            if let Ok(Value::Object(mut run)) = serde_json::from_str::<Value>(&value) {
                run.insert("at".into(), at.into());
                runs.push(Value::Object(run));
            }
        }
        Ok(runs)
    }

    /// Forgets the programs agents ran in the repository.
    ///
    /// # Errors
    /// On a database error.
    pub fn forget_executions(&self, repo: &str) -> Result<(), StoreError> {
        self.db()
            .execute("delete from execution where repo = ?1", [repo])?;
        Ok(())
    }
}

/// The findings co-review learns about together: of one label and severity, in one kind of file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FindingGroup {
    pub label: String,
    pub severity: String,
    pub file_kind: String,
}

impl Outcome {
    #[must_use]
    pub fn group(&self) -> FindingGroup {
        FindingGroup {
            label: self.label.clone(),
            severity: self.severity.clone(),
            file_kind: self.file_kind.clone(),
        }
    }
}

/// A draft's columns, in the order [`to_draft`] reads them.
const DRAFT_COLUMNS: &str = "id, path, side, start_line, end_line, body, suggestion, anchor, \
     reply_to, proposal, created_at, updated_at, replies";

fn to_draft(row: &rusqlite::Row<'_>) -> rusqlite::Result<Draft> {
    let side: String = row.get(2)?;
    let anchor: String = row.get(7)?;
    let proposal: Option<String> = row.get(9)?;
    Ok(Draft {
        id: row.get(0)?,
        path: row.get(1)?,
        side: if side == "deletions" {
            Side::Deletions
        } else {
            Side::Additions
        },
        start: row.get(3)?,
        end: row.get(4)?,
        body: row.get(5)?,
        suggestion: row.get(6)?,
        anchor: serde_json::from_str(&anchor).unwrap_or_default(),
        reply_to: row.get(8)?,
        proposal: proposal.and_then(|p| serde_json::from_str::<Proposal>(&p).ok()),
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        replies: row
            .get::<_, Option<String>>(12)?
            .and_then(|r| serde_json::from_str(&r).ok())
            .unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_folder_is_yours_alone_whether_nit_made_it_or_found_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mode = |d: &std::path::Path| std::fs::metadata(d).unwrap().permissions().mode() & 0o777;
        let fresh = dir.path().join("share/nit");
        make_private(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o700);
        // One an older nit made, readable by everyone.
        let found = dir.path().join("older");
        std::fs::create_dir(&found).unwrap();
        std::fs::set_permissions(&found, std::fs::Permissions::from_mode(0o755)).unwrap();
        make_private(&found).unwrap();
        assert_eq!(mode(&found), 0o700);
    }

    fn draft(id: &str, path: &str, start: u32) -> Draft {
        let at = crate::types::Place {
            path: path.into(),
            side: Side::Additions,
            start,
            end: start,
        };
        Draft {
            id: id.into(),
            anchor: vec!["x".into()],
            ..Draft::written(at, "hm".into())
        }
    }

    #[test]
    fn an_accepted_proposal_is_kept_to_take_back_until_the_draft_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(&dir.path().join("nit.db"), "r").unwrap();
        let proposal: Proposal = serde_json::from_value(serde_json::json!({
            "verdict": "CONFIRMED", "severity": "nit", "trigger": null, "evidence": [], "guideline": null
        }))
        .unwrap();
        let mine = draft("accepted", "a.ts", 3);
        let finding = Draft {
            replies: Vec::new(),
            proposal: Some(proposal.clone()),
            ..mine.clone()
        };
        store.save_draft(&finding).unwrap();
        // Accepted, and edited after that: yours, with the proposal it was on record.
        store.save_draft(&mine).unwrap();
        store.save_draft(&mine).unwrap();
        assert_eq!(store.draft("accepted").unwrap().unwrap().proposal, None);
        assert_eq!(store.proposal("accepted").unwrap(), Some(proposal.clone()));
        store.save_draft(&finding).unwrap();
        assert_eq!(
            store.draft("accepted").unwrap().unwrap().proposal,
            Some(proposal)
        );
        // Another review, and a comment that never was one, have none.
        let other = Store::at(&dir.path().join("nit.db"), "other").unwrap();
        assert_eq!(other.proposal("accepted").unwrap(), None);
        store.save_draft(&draft("typed", "a.ts", 4)).unwrap();
        assert_eq!(store.proposal("typed").unwrap(), None);
        store.delete_draft("accepted").unwrap();
        assert_eq!(store.proposal("accepted").unwrap(), None);
    }

    /// Two nits starting at once for the first time, or two reviews opened together.
    #[test]
    fn a_new_database_opens_from_many_places_at_once() {
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("nit.db");
            std::thread::scope(|s| {
                for _ in 0..16 {
                    s.spawn(|| Store::at(&file, "r").map(drop).unwrap());
                }
            });
        }
    }

    /// An existing user's database, written by the Bun server, reads in full: every draft, ask
    /// thread and apply run of every review. `NIT_COMPAT_DB=<copy of nit.db> cargo test -p nit-app --
    /// --ignored existing_database`. Point it at a copy: opening migrates the file.
    #[test]
    #[ignore = "needs NIT_COMPAT_DB, a copy of a real nit.db"]
    fn an_existing_database_reads_in_full() {
        let file = std::path::PathBuf::from(std::env::var("NIT_COMPAT_DB").unwrap());
        let raw = Connection::open(&file).unwrap();
        let reviews: Vec<String> = raw
            .prepare("select review from draft union select review from ask_thread union select review from agent_run union select review from viewed")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let count = |sql: &str, review: &str| -> usize {
            let found: i64 = raw.query_row(sql, [review], |r| r.get(0)).unwrap();
            usize::try_from(found).unwrap_or(0)
        };
        for review in &reviews {
            let store = Store::at(&file, review).unwrap();
            assert_eq!(
                store.drafts().unwrap().len(),
                count("select count(*) from draft where review = ?1", review)
            );
            assert_eq!(
                store.asks().unwrap().len(),
                count("select count(*) from ask_thread where review = ?1", review),
                "an ask thread did not parse"
            );
            assert_eq!(
                store.agent_run().unwrap().is_some(),
                count("select count(*) from agent_run where review = ?1", review) == 1,
                "the apply run did not parse"
            );
            assert_eq!(
                store.viewed().unwrap().len(),
                count("select count(*) from viewed where review = ?1", review)
            );
        }
        let store = Store::at(&file, "any").unwrap();
        for key in ["theme", "layout", "prefs"] {
            let stored: Option<String> = raw
                .query_row("select value from setting where key = ?1", [key], |r| {
                    r.get(0)
                })
                .optional()
                .unwrap();
            assert_eq!(
                store.setting(key).is_null(),
                stored.is_none(),
                "setting {key}"
            );
        }
        // Every saved pref has a config.toml key to move to.
        let saved: Value = store.setting("prefs");
        for (k, v) in saved.as_object().into_iter().flatten() {
            let one = serde_json::json!({ k.as_str(): v });
            assert_eq!(crate::conf::page::prefs_patch(&one).len(), 1, "pref {k}");
        }
        eprintln!("{} reviews read in full", reviews.len());
    }

    #[test]
    fn drafts_are_per_review_and_ordered_by_place() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nit.db");
        let a = Store::at(&file, "p:a").unwrap();
        let b = Store::at(&file, "p:b").unwrap();
        a.save_draft(&draft("d2", "z.ts", 1)).unwrap();
        a.save_draft(&draft("d1", "a.ts", 9)).unwrap();
        b.save_draft(&draft("d3", "a.ts", 1)).unwrap();

        let ids: Vec<_> = a.drafts().unwrap().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, ["d1", "d2"]);
        a.delete_draft("d3").unwrap();
        assert_eq!(
            b.drafts().unwrap().len(),
            1,
            "one review cannot delete another's draft"
        );
    }

    #[test]
    fn settings_viewed_and_asks_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(&dir.path().join("nit.db"), "p:a").unwrap();
        assert_eq!(s.setting("theme"), Value::Null);
        s.set_setting("theme", &serde_json::json!({"mode": "dark"}))
            .unwrap();
        assert_eq!(s.setting("theme"), serde_json::json!({"mode": "dark"}));

        s.set_viewed("a.ts", true, Some("h"), Some("text")).unwrap();
        assert_eq!(
            s.viewed().unwrap(),
            [Viewed {
                path: "a.ts".into(),
                hash: Some("h".into())
            }]
        );
        assert_eq!(s.viewed_text("a.ts").as_deref(), Some("text"));
        assert_eq!(
            s.viewed_by_review().unwrap()[&s.review],
            s.viewed().unwrap()
        );
        s.set_viewed("a.ts", false, None, None).unwrap();
        assert_eq!(s.viewed().unwrap().len(), 0);
    }

    fn outcome(draft: &str, fate: Fate, at: i64) -> Outcome {
        Outcome {
            draft: draft.into(),
            fate,
            label: "nit".into(),
            severity: "nit".into(),
            gist: format!("gist {at}"),
            file_kind: ".ts".into(),
            at,
        }
    }

    #[test]
    fn outcomes_are_per_repository_newest_first_and_only_the_last_500() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nit.db");
        let s = Store::at(&file, "p:a").unwrap();
        let other = Store::at(&file, "p:b").unwrap();
        let dismissed = Fate::Dismissed(None);
        for at in 0..510 {
            s.record_outcome("repo", &outcome(&format!("d{at}"), dismissed, at))
                .unwrap();
        }
        other
            .record_outcome("elsewhere", &outcome("e", Fate::Accepted, 1))
            .unwrap();

        let kept = s.outcomes("repo").unwrap();
        assert_eq!(kept.len(), OUTCOMES_KEPT);
        assert_eq!(kept[0], outcome("d509", dismissed, 509));
        assert_eq!(kept.last().unwrap().at, 10, "the oldest go first");
        assert_eq!(
            s.outcomes("elsewhere").unwrap(),
            [outcome("e", Fate::Accepted, 1)]
        );

        s.forget_outcomes("repo").unwrap();
        assert_eq!(s.outcomes("repo").unwrap(), []);
        assert_eq!(
            s.outcomes("elsewhere").unwrap().len(),
            1,
            "another repository's stay"
        );
    }

    #[test]
    fn a_proposal_has_one_outcome_its_latest_and_can_wait_again() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(&dir.path().join("nit.db"), "p:a").unwrap();
        s.record_outcome("repo", &outcome("d", Fate::Dismissed(None), 1))
            .unwrap();
        let wrong = Fate::Dismissed(Some(DismissReason::Wrong));
        s.record_outcome("repo", &outcome("d", wrong, 2)).unwrap();
        assert_eq!(s.outcomes("repo").unwrap(), [outcome("d", wrong, 2)]);
        s.forget_outcome("d").unwrap();
        assert_eq!(s.outcomes("repo").unwrap(), []);
    }

    #[test]
    fn forgetting_a_group_forgets_its_dismissals_and_keeps_what_was_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(&dir.path().join("nit.db"), "p:a").unwrap();
        s.record_outcome("repo", &outcome("a", Fate::Dismissed(None), 1))
            .unwrap();
        s.record_outcome("repo", &outcome("b", Fate::Accepted, 2))
            .unwrap();
        let elsewhere = Outcome {
            file_kind: ".rs".into(),
            ..outcome("c", Fate::Dismissed(None), 3)
        };
        s.record_outcome("repo", &elsewhere).unwrap();
        s.forget_dismissals("repo", &outcome("a", Fate::Accepted, 0).group())
            .unwrap();
        assert_eq!(
            s.outcomes("repo").unwrap(),
            [elsewhere, outcome("b", Fate::Accepted, 2)]
        );
    }

    /// The dismissals an older nit remembered become outcomes, at every open: one still running
    /// may write more.
    #[test]
    fn an_older_nits_dismissals_move_into_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nit.db");
        drop(Store::at(&file, "p:a").unwrap());
        let older = Connection::open(&file).unwrap();
        older
            .execute(
                "insert into dismissal (repo, label, severity, gist, file_kind, at) values ('repo', 'issue', 'important', 'It breaks.', '.tsx', 4)",
                [],
            )
            .unwrap();
        let s = Store::at(&file, "p:a").unwrap();
        let moved = s.outcomes("repo").unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].fate, Fate::Dismissed(None));
        assert_eq!(
            (moved[0].label.as_str(), moved[0].gist.as_str(), moved[0].at),
            ("issue", "It breaks.", 4)
        );
        let left: i64 = older
            .query_row("select count(*) from dismissal", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
        drop(Store::at(&file, "p:a").unwrap());
        assert_eq!(s.outcomes("repo").unwrap().len(), 1, "moved once");
    }

    /// Kept answers are the repository's, the least recently used go first, and one too long
    /// isn't kept.
    #[test]
    fn answers_are_kept_by_repository_and_use() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(&dir.path().join("nit.db"), "p:a").unwrap();
        let answer = serde_json::json!({"data": {"files": []}, "text": "No changes."});
        s.keep_fact("repo", "k1", &answer, 1).unwrap();
        assert_eq!(s.fact("repo", "k1", 2).unwrap(), Some(answer.clone()));
        assert_eq!(s.fact("other", "k1", 2).unwrap(), None);
        for i in 0..FACTS_KEPT {
            s.keep_fact(
                "repo",
                &format!("n{i}"),
                &answer,
                3 + i64::try_from(i).unwrap(),
            )
            .unwrap();
        }
        assert_eq!(s.facts_kept("repo").unwrap().0, FACTS_KEPT);
        assert_eq!(
            s.fact("repo", "k1", 9_999).unwrap(),
            None,
            "used least lately"
        );
        let long = serde_json::json!({"text": "x".repeat(MOST_FACT)});
        s.keep_fact("repo", "long", &long, 10_000).unwrap();
        assert_eq!(s.fact("repo", "long", 10_001).unwrap(), None);
        s.forget_facts("repo").unwrap();
        assert_eq!(s.facts_kept("repo").unwrap(), (0, 0));
    }

    #[test]
    fn programs_agents_ran_are_kept_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(&dir.path().join("nit.db"), "p:a").unwrap();
        for i in 0..=EXECUTIONS_KEPT {
            let run = serde_json::json!({"program": format!("return {i};"), "calls": []});
            s.record_execution("repo", &run, i64::try_from(i).unwrap())
                .unwrap();
        }
        let runs = s.executions("repo").unwrap();
        assert_eq!(runs.len(), EXECUTIONS_KEPT);
        assert_eq!(runs[0]["program"], format!("return {EXECUTIONS_KEPT};"));
        assert_eq!(runs[0]["at"], i64::try_from(EXECUTIONS_KEPT).unwrap());
        s.forget_executions("repo").unwrap();
        assert_eq!(s.executions("repo").unwrap(), Vec::<Value>::new());
    }
}
