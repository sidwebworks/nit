//! The reviewer's comments before they are sent, and the questions asked of the agent.

use axum::extract::{Path as UrlPath, State};
use axum::Json;
use serde_json::{json, Value};

use super::api::{fail, internal, ok, valid_node_id, ApiResult};
use super::state::{AppState, Shared};
use nit_ai::learned::Change;
use nit_app::types::{now_ms, Draft, Side};
use nit_repo::git;

/// A draft from the page, checked. The page may keep or clear a proposal it was given, and
/// dismiss it or bring it back, never make one.
fn parse_draft(s: &AppState, v: &Value) -> Option<Draft> {
    let id_ok = v["id"].as_str().is_some_and(|id| {
        (6..=64).contains(&id.len())
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    });
    let reply_ok = v["replyTo"].as_str().is_none_or(valid_node_id);
    let mut d: Draft = serde_json::from_value(Value::Object(
        v.as_object()?
            .iter()
            .filter(|(k, _)| *k != "proposal")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    ))
    .ok()?;
    if !id_ok || !reply_ok || !s.valid_path(&d.path) || d.end < d.start {
        return None;
    }
    d.proposal = kept_proposal(s.store.proposal(&d.id).ok().flatten(), &v["proposal"]);
    // The thread with your coding agent is nit's to write: a page's older copy can't undo it.
    d.replies = s
        .store
        .draft(&d.id)
        .ok()
        .flatten()
        .map_or_else(Vec::new, |stored| stored.replies);
    let now = now_ms();
    if d.created_at == 0 {
        d.created_at = now;
    }
    d.updated_at = now;
    Some(d)
}

/// The proposal a saved draft keeps: the one nit stored for it, as long as the page sends one.
/// Accepting or changing it sends none, and taking that back sends it again. Of what the page
/// sends, only whether the reviewer dismissed it, and why, is taken: the rest is the co-review's,
/// not the page's to write.
fn kept_proposal(
    stored: Option<nit_app::types::Proposal>,
    from_page: &Value,
) -> Option<nit_app::types::Proposal> {
    let mut proposal = stored.filter(|_| from_page.is_object())?;
    proposal.dismissed = from_page["dismissed"] == true;
    proposal.reason = from_page["reason"]
        .as_str()
        .filter(|_| proposal.dismissed)
        .and_then(nit_app::types::DismissReason::named);
    Some(proposal)
}

/// `PUT /drafts/{id}`: the draft whole, as the page has it.
pub(super) async fn save_draft(
    State(s): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Value>,
) -> ApiResult {
    let d = parse_draft(&s, &body).ok_or_else(|| fail(400, "invalid draft"))?;
    if d.id != id {
        return Err(fail(400, "the draft's id is not the one in its address"));
    }
    // What the reviewer just did with a proposal, if anything: what later co-reviews learn from.
    let before = s.store.draft(&d.id).map_err(internal)?;
    match nit_ai::learned::on_save(before.as_ref(), &d, now_ms()) {
        Change::Record(outcome) => s
            .store
            .record_outcome(&super::learned::repo_key(&s), &outcome)
            .map_err(internal)?,
        Change::Forget => s.store.forget_outcome(&d.id).map_err(internal)?,
        Change::Keep => {}
    }
    s.store.save_draft(&d).map_err(internal)?;
    // The draft as the page sent it, checked: a reply's thread only when it named one.
    let mut saved = serde_json::to_value(&d).map_err(internal)?;
    if body.get("replyTo").is_none() {
        if let Some(saved) = saved.as_object_mut() {
            saved.remove("replyTo");
        }
    }
    ok(saved)
}

pub(super) async fn delete_draft(
    State(s): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult {
    // A proposal deleted outright counts as dismissed too, unless it already was.
    let stored = s.store.draft(&id).map_err(internal)?;
    if let Some(outcome) = stored.and_then(|d| nit_ai::learned::on_delete(&d, now_ms())) {
        s.store
            .record_outcome(&super::learned::repo_key(&s), &outcome)
            .map_err(internal)?;
    }
    s.store.delete_draft(&id).map_err(internal)?;
    s.desk_forget(&id);
    ok(json!({"ok": true}))
}

/// One apply at a time: read, checked and written as one, or two at once would both write the
/// file from what it was before either, and the first one's lines would be lost.
// One lock for every apply in every review; per-file locks if applies ever queue.
static APPLYING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) async fn apply_suggestion(
    State(s): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult {
    let d = s.draft_or_404(&id)?;
    let Some(suggestion) = d
        .suggestion
        .as_deref()
        .filter(|_| d.side == Side::Additions)
    else {
        return Err(fail(400, "not a suggestion"));
    };
    let file = git::safe_path(&s.root, &d.path).map_err(|e| fail(400, e.to_string()))?;
    let _one = APPLYING.lock().await;
    let before = tokio::fs::read(&file)
        .await
        .map_err(|_| fail(409, "The file no longer exists."))?;
    let Some(after) = with_suggestion(&before, d.start, d.end, &d.anchor, suggestion) else {
        return Err(fail(
            409,
            "These lines changed since the suggestion was written.",
        ));
    };
    s.own_write(git::write_file(&file, &after))
        .await
        .map_err(internal)?;
    s.store.delete_draft(&d.id).map_err(internal)?;
    s.desk_forget(&d.id);
    ok(json!({"ok": true}))
}

/// A change put back in the working tree: `expect` the lines from `start` as they are now, `put`
/// the base's in their place.
#[derive(serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct Revert {
    path: String,
    /// The first line of `expect` in the working tree's file, from 1.
    start: u32,
    /// The lines as the diff showed them, with the context around the change.
    expect: Vec<String>,
    /// What goes in their place: the base's lines, with the same context.
    put: Vec<String>,
}

/// Puts the base's lines back in the working tree for one change of the diff. Its undo is the
/// same call with `expect` and `put` swapped.
pub(super) async fn revert_change(State(s): State<Shared>, Json(b): Json<Revert>) -> ApiResult {
    let file = git::safe_path(&s.root, &b.path).map_err(|e| fail(400, e.to_string()))?;
    let _one = APPLYING.lock().await;
    let before = tokio::fs::read(&file)
        .await
        .map_err(|_| fail(409, "The file no longer exists."))?;
    let start = b.start.max(1);
    let end = u32::try_from(b.expect.len())
        .ok()
        .and_then(|n| start.checked_add(n)?.checked_sub(1))
        .ok_or_else(|| fail(400, "too many lines"))?;
    let put: Vec<&str> = b.put.iter().map(String::as_str).collect();
    let Some(after) = replaced(&before, start, end, &b.expect, &put) else {
        return Err(fail(409, "These lines changed since the diff was read."));
    };
    s.own_write(git::write_file(&file, &after))
        .await
        .map_err(internal)?;
    ok(json!({"ok": true}))
}

/// `file` with `suggestion` in place of its lines `start` to `end` (from 1), when those lines
/// are still `anchor`; `None` when they changed. Every other line keeps its bytes as they
/// are: a file is not all UTF-8 because the lines commented on are. Lines that end in `\r\n`
/// are replaced by lines that do too.
fn with_suggestion(
    file: &[u8],
    start: u32,
    end: u32,
    anchor: &[String],
    suggestion: &str,
) -> Option<Vec<u8>> {
    replaced(
        file,
        start,
        end,
        anchor,
        &suggestion.split('\n').collect::<Vec<_>>(),
    )
}

/// `file` with the lines `put` in place of its lines `start` to `end` (from 1; `end` one short
/// of `start` puts them before `start`), when those lines are still `anchor`.
fn replaced(file: &[u8], start: u32, end: u32, anchor: &[String], put: &[&str]) -> Option<Vec<u8>> {
    let mut lines: Vec<&[u8]> = file.split(|b| *b == b'\n').collect();
    let (from, to) = (
        start.saturating_sub(1) as usize,
        (end as usize).min(lines.len()),
    );
    let unchanged = from <= to
        && lines[from..to]
            .iter()
            .copied()
            .eq(anchor.iter().map(String::as_bytes));
    if !unchanged {
        return None;
    }
    // The file's last line, with no line end at all, keeps none.
    let ends = |l: Option<&&[u8]>| l.is_some_and(|l| l.ends_with(b"\r"));
    let (crlf, last_crlf) = (ends(lines[from..to].first()), ends(lines[from..to].last()));
    let count = put.len();
    let inserted: Vec<Vec<u8>> = put
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let mut l = l.as_bytes().to_vec();
            if crlf && (i + 1 < count || last_crlf) && !l.ends_with(b"\r") {
                l.push(b'\r');
            }
            l
        })
        .collect();
    lines.splice(from..to, inserted.iter().map(Vec::as_slice));
    Some(lines.join(&b'\n'))
}

pub(super) async fn asks(State(s): State<Shared>) -> ApiResult {
    ok(s.place_asks().await)
}

pub(super) async fn delete_ask(State(s): State<Shared>, UrlPath(id): UrlPath<String>) -> ApiResult {
    s.store.delete_ask(&id).map_err(internal)?;
    ok(json!({"ok": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proposal_is_kept_cleared_or_dismissed_by_the_page_never_written_by_it() {
        let stored: nit_app::types::Proposal = serde_json::from_value(json!({
            "verdict": "CONFIRMED", "severity": "important", "trigger": "x", "evidence": ["a.ts:1"], "guideline": null
        }))
        .unwrap();
        // Sent back as it was: kept, and what the page says of its fields is not taken.
        let kept = kept_proposal(
            Some(stored.clone()),
            &json!({"severity": "nit", "trigger": "y"}),
        );
        assert_eq!(kept, Some(stored.clone()));
        // Dismissed, then brought back: the one thing the page decides.
        let dismissed = kept_proposal(Some(stored.clone()), &json!({"dismissed": true})).unwrap();
        assert!(dismissed.dismissed);
        let back = kept_proposal(Some(dismissed), &json!({"dismissed": false})).unwrap();
        assert!(!back.dismissed);
        // And why it was dismissed, when it was, in words nit knows.
        let wrong = kept_proposal(
            Some(stored.clone()),
            &json!({"dismissed": true, "reason": "wrong"}),
        );
        assert_eq!(
            wrong.unwrap().reason,
            Some(nit_app::types::DismissReason::Wrong)
        );
        let odd = kept_proposal(
            Some(stored.clone()),
            &json!({"dismissed": true, "reason": "boring"}),
        );
        assert_eq!(odd.unwrap().reason, None);
        let waiting = kept_proposal(
            Some(stored.clone()),
            &json!({"dismissed": false, "reason": "wrong"}),
        );
        assert_eq!(
            waiting.unwrap().reason,
            None,
            "only a dismissal has a reason"
        );
        // Accepted or edited: the page sends none, and it is the reviewer's comment.
        assert_eq!(kept_proposal(Some(stored), &Value::Null), None);
        // The page can't make one.
        assert_eq!(kept_proposal(None, &json!({"verdict": "CONFIRMED"})), None);
    }

    #[test]
    fn a_suggestion_replaces_its_lines_and_keeps_every_other_byte() {
        // Latin-1: the é of the first line is one byte, 0xE9, which is not UTF-8.
        let file = b"// caf\xe9\nlet a = 1;\nlet b = 2;\n";
        let anchor = ["let a = 1;".to_owned()];
        let after = with_suggestion(file, 2, 2, &anchor, "let a = 10;\nlet c = 3;");
        assert_eq!(
            after.as_deref(),
            Some(&b"// caf\xe9\nlet a = 10;\nlet c = 3;\nlet b = 2;\n"[..])
        );
        // Lines that are no longer the ones commented on are left alone.
        assert_eq!(with_suggestion(file, 3, 3, &anchor, "x"), None);
        assert_eq!(with_suggestion(file, 9, 9, &anchor, "x"), None);
    }

    #[test]
    fn a_suggestion_in_a_crlf_file_keeps_its_line_ends() {
        let file = b"let a = 1;\r\nlet b = 2;\r\n";
        let anchor = ["let a = 1;\r".to_owned()];
        let after = with_suggestion(file, 1, 1, &anchor, "let a = 10;\nlet c = 3;");
        assert_eq!(
            after.as_deref(),
            Some(&b"let a = 10;\r\nlet c = 3;\r\nlet b = 2;\r\n"[..])
        );
        let unended = b"let a = 1;\r\nlet b = 2;";
        let anchor = ["let a = 1;\r".to_owned(), "let b = 2;".to_owned()];
        assert_eq!(
            with_suggestion(unended, 1, 2, &anchor, "x\ny").as_deref(),
            Some(&b"x\r\ny"[..])
        );
    }

    #[test]
    fn reverting_a_change_puts_the_base_lines_back() {
        let v = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        // Changed lines: the new line goes, the old one comes back, the context stays.
        let file = b"a\nNEW\nc\n";
        let after = replaced(file, 1, 3, &v(&["a", "NEW", "c"]), &["a", "old", "c"]);
        assert_eq!(after.as_deref(), Some(&b"a\nold\nc\n"[..]));
        // Added lines only: they go.
        let file = b"a\nadded\nc\n";
        let after = replaced(file, 1, 3, &v(&["a", "added", "c"]), &["a", "c"]);
        assert_eq!(after.as_deref(), Some(&b"a\nc\n"[..]));
        // Removed lines only: they come back between their context.
        let file = b"a\r\nc\r\n";
        let after = replaced(file, 1, 2, &v(&["a\r", "c\r"]), &["a\r", "gone\r", "c\r"]);
        assert_eq!(after.as_deref(), Some(&b"a\r\ngone\r\nc\r\n"[..]));
        // And at the top of a file with no context before it, put before the first line.
        let after = replaced(b"c\n", 1, 0, &[], &["gone"]);
        assert_eq!(after.as_deref(), Some(&b"gone\nc\n"[..]));
        // Lines changed since the diff was read: nothing is written.
        let file = b"a\nedited\nc\n";
        assert_eq!(
            replaced(file, 1, 3, &v(&["a", "NEW", "c"]), &["a", "old", "c"]),
            None
        );
        // Undo is the same call swapped.
        let undone = replaced(
            b"a\nold\nc\n",
            1,
            3,
            &v(&["a", "old", "c"]),
            &["a", "NEW", "c"],
        );
        assert_eq!(undone.as_deref(), Some(&b"a\nNEW\nc\n"[..]));
    }
}
