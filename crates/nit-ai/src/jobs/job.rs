//! A read-only job (a co-review, a question, the reading guide, learning from past reviews): its
//! parts run, their answers checked and joined, and what it ends with kept.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use nit_agents::{Access, SessionConfig};
use nit_app::types::{
    now_ms, AskThread, AskTurn, Draft, FileCategory, Job, JobKind, JobProgress, Lens, LiveEvent,
    Place, RunState, Unchecked,
};
use nit_code::patch::changed_paths;
use nit_repo::git;
use serde_json::Value;
use tokio::sync::watch;

use super::drive::{drive, Speech};
use super::guide::place_guide;
use super::setup::{failure_text, open_failure, Failed};
use super::{ask, guide, Inner, Setup, Slot};
use crate::coreview::account::account;
use crate::coreview::findings::{self, merged, proposals, resolved_by, Merged, Review};
use crate::coreview::{self, most_findings};
use crate::guidelines::Guidelines;
use crate::schema::Findings;
use crate::tools::Toolset;

pub(super) const NO_ANSWER: &str = "The agent ended without the answer nit asked for.";

/// A job's structured answer, if it fits the schema it was asked for. Both agents are held to the
/// schema, but nit reads the answer only once it has checked it; none at all is a failure too,
/// not an empty answer.
pub(super) fn fitted(
    schema: Option<&Value>,
    answer: Option<Value>,
) -> Result<Option<Value>, String> {
    match (schema, &answer) {
        (Some(schema), Some(answer)) => crate::schema::check(schema, answer)
            .map_err(|why| format!("The answer wasn't in the shape nit asked for ({why})."))?,
        (Some(_), None) => return Err(NO_ANSWER.into()),
        (None, _) => {}
    }
    Ok(answer)
}

/// What a job's reviewers answered, once every part is in: a review's findings as one, or any
/// other job's answer (words, or JSON in the shape it asked for).
pub(super) enum Answer {
    Review(Merged),
    Other(Option<Value>),
}

/// A review's parts' answers as one; a part that failed is said in `unchecked`, and the review
/// fails only when every part did. `None` when a part was stopped.
pub(super) fn joined(
    parts: &[Vec<String>],
    answers: Vec<(usize, Result<Option<Value>, Failed>)>,
) -> Result<Option<Merged>, Failed> {
    let n = answers.len();
    let mut kept: Vec<Findings> = Vec::new();
    let mut failed: Vec<Unchecked> = Vec::new();
    let mut first_error = None;
    for (i, answer) in answers {
        let answer = answer.and_then(|a| {
            a.map(|a| {
                serde_json::from_value::<Findings>(a).map_err(|e| Failed::from(e.to_string()))
            })
            .transpose()
        });
        match answer {
            Ok(Some(a)) => kept.push(a),
            Ok(None) => return Ok(None),
            Err(e) => {
                if n > 1 {
                    let files = parts.get(i).map_or(0, Vec::len);
                    failed.push(Unchecked {
                        path: None,
                        what: format!(
                            "Reviewer {} of {n} ({files} files) didn't finish: {e}",
                            i + 1
                        ),
                    });
                }
                first_error.get_or_insert(e);
            }
        }
    }
    if kept.is_empty() {
        return Err(first_error.unwrap_or_else(|| NO_ANSWER.into()));
    }
    let mut out = merged(kept);
    out.answer.unchecked.extend(failed);
    Ok(Some(out))
}

/// What a job does with its answer once it is in.
pub enum Finish {
    /// Saves the reading order under `key`, fitted to the files `patch` changes.
    Guide { patch: Arc<String>, key: String },
    /// Turns the findings that survive nit's checks into proposed drafts, against the change as
    /// it is when the answer comes in: the same moment the files are read.
    /// Its account of the review is saved under `key`, with or without proposals.
    Review(Box<ReviewDone>),
    /// Keeps the answer with the lines' conversation.
    Ask {
        at: Place,
        anchor: Vec<String>,
        question: String,
    },
    /// Adds the rules raised in two or more of the pull requests read (`links`, each one's
    /// address) to the REVIEW.md at `path`, as it is when the answer comes in.
    Learn {
        path: PathBuf,
        links: BTreeMap<u64, String>,
    },
}

/// What a co-review's answer is checked against and kept with.
pub struct ReviewDone {
    pub guidelines: Guidelines,
    pub nits: bool,
    pub merge_base: String,
    pub key: String,
    /// Which changed files are generated, tests or docs.
    pub categories: BTreeMap<String, FileCategory>,
    pub lens: Lens,
    /// The commit reviewed, and the last co-review's when only what came since was.
    pub head: String,
    pub since: Option<String>,
    /// The waiting proposals the prompt listed, for those the new commits resolved.
    pub earlier: Vec<Draft>,
    /// Changed behaviour no test in the change touches, by nit's own reading (`untested`).
    pub gaps: Vec<nit_app::types::Unchecked>,
    /// The scanners' findings the reviewer was given, for what it made of each
    /// (`findings::security_verdicts`).
    pub security: Vec<nit_app::types::SecurityFinding>,
    /// The pull request's threads when it was asked: no finding is proposed on their lines.
    pub posted: Vec<nit_repo::github::types::Thread>,
}

impl Finish {
    /// The kind of job this ending belongs to.
    #[must_use]
    pub fn kind(&self) -> JobKind {
        match self {
            Self::Guide { .. } => JobKind::Guide,
            Self::Review(_) => JobKind::Review,
            Self::Ask { .. } => JobKind::Ask,
            Self::Learn { .. } => JobKind::Learn,
        }
    }

    /// What the agent is told it is doing.
    fn instructions(&self) -> &'static str {
        match self {
            Self::Guide { .. } => guide::GUIDE_INSTRUCTIONS,
            Self::Review(_) => coreview::prompt::REVIEW_INSTRUCTIONS.as_str(),
            Self::Ask { .. } => ask::ASK_INSTRUCTIONS,
            Self::Learn { .. } => crate::history::INSTRUCTIONS,
        }
    }

    /// The shape its answer must have; a question is answered in words.
    fn schema(&self) -> Option<Value> {
        match self {
            Self::Guide { .. } => Some(guide::guide_schema()),
            Self::Review(_) => Some(coreview::prompt::findings_schema()),
            Self::Ask { .. } => None,
            Self::Learn { .. } => Some(crate::history::schema()),
        }
    }
}

/// The most reviewers of one review whose sessions run at once: two parts' angles and rules.
const PARTS_AT_ONCE: usize = 8;

/// Runs each prompt with `part`, `PARTS_AT_ONCE` at a time: the answers in the prompts' order.
async fn each_part<T, F: std::future::Future<Output = T>>(
    prompts: Vec<String>,
    part: impl Fn(usize, String) -> F,
) -> Vec<(usize, T)> {
    let mut answers: Vec<(usize, T)> = futures_util::stream::iter(prompts.into_iter().enumerate())
        .map(|(i, prompt)| {
            let run = part(i, prompt);
            async move { (i, run.await) }
        })
        .buffer_unordered(PARTS_AT_ONCE)
        .collect()
        .await;
    answers.sort_by_key(|(i, _)| *i);
    answers
}

/// One part of a job, as [`Inner::part`] runs it: the `i`th prompt in its own session.
struct PartRun<'a> {
    /// A review's part: its files, and which of them nit sets aside. Its reviewer is sent back
    /// to check what its answer leaves open (`findings::open`).
    closing: Option<(&'a [String], &'a BTreeMap<String, FileCategory>)>,
    i: usize,
    prompt: String,
    setup: &'a Setup,
    config: SessionConfig,
    speech: Speech,
    stopped: watch::Receiver<bool>,
    /// What its answer is checked against.
    schema: Option<&'a Value>,
    /// The changed files the parts review, and those read so far.
    changed: &'a HashSet<&'a str>,
    read: &'a Mutex<HashSet<String>>,
}

/// One reviewer's prompt, and the changed files it reads (none for a job that isn't a review).
pub struct Part {
    pub prompt: String,
    pub files: Vec<String>,
}

impl Part {
    /// A prompt that is the whole job.
    #[must_use]
    pub fn whole(prompt: String) -> Vec<Self> {
        vec![Self {
            prompt,
            files: Vec::new(),
        }]
    }
}

/// A read-only job: a reviewer's turn over each part's prompt, each its own session, run
/// together; Read in the checkout plus nit's tools. What it is, what it is told and the shape
/// of its answer follow from how it ends ([`Finish`]).
pub struct JobRequest {
    pub parts: Vec<Part>,
    /// The guidelines the prompt carries, for the job's summary of them.
    pub guidelines: Option<Guidelines>,
    /// nit's address and the tools this job gets there.
    pub tools: Option<(String, Toolset)>,
    /// The conversation a follow-up continues.
    pub resume: Option<String>,
    pub finish: Finish,
}

impl Inner {
    /// Runs a job to its end, then announces how it ended.
    pub(super) async fn job(
        self: Arc<Self>,
        request: JobRequest,
        setup: Result<Setup, Failed>,
        stopped: watch::Receiver<bool>,
    ) {
        let mut slot = Slot::of(&self);
        let JobRequest {
            parts,
            tools,
            resume,
            finish,
            ..
        } = request;
        let instructions = finish.instructions();
        // What the answer is checked against, once it comes back.
        let output = finish.schema();
        let speech = if output.is_some() {
            Speech::Quiet
        } else {
            Speech::Answer
        };
        // A review's parts are checked for what they leave open, against which files are set
        // aside.
        let categories = match &finish {
            Finish::Review(done) => Some(done.categories.clone()),
            _ => None,
        };
        let (prompts, parts): (Vec<String>, Vec<Vec<String>>) =
            parts.into_iter().map(|p| (p.prompt, p.files)).unzip();
        let changed: HashSet<&str> = parts.iter().flatten().map(String::as_str).collect();
        let read: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
        if categories.is_some() {
            self.update_job(|job| {
                job.progress = Some(JobProgress {
                    parts: prompts.len(),
                    files: changed.len(),
                    ..JobProgress::default()
                });
            });
        }
        let this: &Inner = &self;
        let schema = output.as_ref();
        let result = async {
            let setup = setup?;
            let (_served, server) = this.serve_tools(tools);
            let part = |i: usize, prompt: String| {
                // Each reviewer resumes only its own conversations; only a one-part job resumes.
                let resume = if i == 0 {
                    setup.resumable(resume.as_deref())
                } else {
                    None
                };
                let config = this.config(
                    &setup,
                    Access::ReadOnly,
                    instructions,
                    server.clone(),
                    output.clone(),
                    resume,
                );
                this.part(PartRun {
                    closing: categories
                        .as_ref()
                        .and_then(|c| Some((parts.get(i)?.as_slice(), c))),
                    i,
                    prompt,
                    setup: &setup,
                    config,
                    speech,
                    stopped: stopped.clone(),
                    schema,
                    changed: &changed,
                    read: &read,
                })
            };
            let mut answers = each_part(prompts, part).await;
            if categories.is_some() {
                return Ok(joined(&parts, answers)?.map_or(Answer::Other(None), Answer::Review));
            }
            answers
                .pop()
                .map_or(Ok(None), |(_, a)| a)
                .map(Answer::Other)
        }
        .await;
        // Set by `run_job` and taken only here.
        let Some(job) = self.lock().job.clone() else {
            return;
        };
        let stop_asked = *stopped.borrow();
        let job = self
            .ended(
                job,
                finish,
                result,
                stop_asked,
                coreview::part_count(&parts),
            )
            .await;
        slot.held = false;
        self.release(Some(&LiveEvent::Job { job }));
    }

    /// The job as it ends: its answer finished (`finish`), or why not. `parts` is how many
    /// parts a review was read in.
    async fn ended(
        &self,
        mut job: Job,
        finish: Finish,
        result: Result<Answer, Failed>,
        stop_asked: bool,
        parts: usize,
    ) -> Job {
        match result {
            Ok(answer) if !stop_asked => {
                if let Err(e) = self.finish(finish, answer, &mut job, parts).await {
                    job.error = Some(e);
                }
            }
            Ok(_) => {}
            Err(Failed { text, needs }) => {
                if !stop_asked {
                    job.error = Some(text);
                    job.needs = needs;
                }
            }
        }
        job.state = RunState::ended(stop_asked, job.error.as_deref());
        job.ended_at = Some(now_ms());
        job
    }

    /// One part of a job: its own session over its prompt, to the end, its answer checked; a
    /// review's reviewer is sent back for what its answer leaves open.
    async fn part(&self, run: PartRun<'_>) -> Result<Option<Value>, Failed> {
        let answer = self.part_answer(run).await;
        // Done once its last turn is: a review's is the one that checked what it left open.
        self.update_job(|job| {
            if let Some(p) = job.progress.as_mut() {
                p.done += 1;
            }
        });
        self.tell_job();
        answer
    }

    async fn part_answer(&self, run: PartRun<'_>) -> Result<Option<Value>, Failed> {
        let PartRun {
            closing,
            i,
            prompt,
            setup,
            config,
            speech,
            stopped,
            schema,
            changed,
            read,
        } = run;
        let mut session = self
            .open(setup, config)
            .await
            .map_err(|e| open_failure(setup.reviewer(), &e))?;
        let mut heard = |e: LiveEvent| {
            if let LiveEvent::Delta { text } = &e {
                self.update_job(|job| job.answer.push_str(text));
            }
            if let LiveEvent::Tool { target, .. } = &e {
                self.count_read(target, changed, read);
            }
            self.emit(e);
        };
        let ended = drive(
            session.as_mut(),
            prompt,
            &self.root,
            Access::ReadOnly,
            speech,
            stopped.clone(),
            &mut heard,
        )
        .await
        .map_err(|e| e.to_string());
        let session_id = session.native_id().map(|id| setup.mark(id));
        self.update_job(|job| {
            if i == 0 {
                job.session_id = session_id.or(job.session_id.take());
            }
            if let (Ok(ended), Speech::Answer) = (&ended, speech) {
                job.answer.clone_from(&ended.answer);
            }
        });
        self.tell_job();
        let ended = ended?;
        let answer = match ended.failure {
            _ if ended.stopped => return Ok(None),
            Some(failure) => return Err(failure_text(setup.reviewer(), &failure, setup.keyed())),
            None => fitted(schema, ended.structured)?,
        };
        let (Some((files, categories)), Some(answer)) = (closing, answer.clone()) else {
            return Ok(answer);
        };
        let mut answer: Findings = serde_json::from_value(answer).map_err(|e| e.to_string())?;
        // "Couldn't check" isn't an answer while a tool reaches it: back it goes, with what's
        // open, while each turn leaves less open than the one before.
        let mut asked = usize::MAX;
        for _ in 0..findings::CLOSING_TURNS {
            let open = findings::open(&answer, files, categories);
            if open.is_empty() || open.len() >= asked {
                break;
            }
            asked = open.len();
            let more = drive(
                session.as_mut(),
                findings::closing_turn(&open),
                &self.root,
                Access::ReadOnly,
                speech,
                stopped.clone(),
                &mut heard,
            )
            .await;
            // A turn that broke or was stopped leaves the answer as it was.
            let Ok(more) = more else { break };
            if more.stopped || more.failure.is_some() {
                break;
            }
            let next = fitted(schema, more.structured)
                .ok()
                .flatten()
                .and_then(|next| serde_json::from_value::<Findings>(next).ok());
            let Some(next) = next else { break };
            answer = findings::closed(answer, next);
        }
        Ok(serde_json::to_value(answer)
            .map(Some)
            .map_err(|e| e.to_string())?)
    }

    /// A co-review's answer: its findings that hold become proposed drafts, and its account of
    /// the review is kept under `done.key`, with or without them.
    async fn review_done(
        &self,
        done: ReviewDone,
        found: Merged,
        job: &mut Job,
        parts: usize,
    ) -> Result<(), String> {
        let ReviewDone {
            guidelines,
            nits,
            merge_base,
            key,
            categories,
            lens,
            head,
            since,
            earlier,
            gaps,
            security,
            posted,
        } = done;
        let existing = self.store.drafts().map_err(|e| e.to_string())?;
        let files = git::ls_files(&self.root).await;
        let patch = nit_repo::assemble::diff(&self.root, &merge_base, false).await;
        let review = Review {
            patch: &patch,
            guidelines: &guidelines,
            existing: &existing,
            posted: &posted,
            files: &files,
            nits,
            most: most_findings(parts),
            root: &self.root,
            merge_base: &merge_base,
        };
        let (drafts, dropped) = proposals(&found, &review).await;
        for draft in &drafts {
            self.store.save_draft(draft).map_err(|e| e.to_string())?;
        }
        let out = &found.answer;
        let mut report = account(out, &patch, &files, &categories, parts);
        report.at = now_ms();
        report.found = drafts.len();
        report.dropped = dropped;
        report.guidelines = job.guidelines.clone();
        report.lens = lens;
        report.head = head;
        report.since = since;
        report.untested = gaps;
        report.security = findings::security_verdicts(out, &drafts, &security);
        // Taken off the diff: what they asked for is done. One accepted since is yours to keep.
        for d in resolved_by(out, &earlier) {
            let still = self.store.draft(&d.id).ok().flatten();
            if still.is_some_and(|x| x.proposal.is_some()) {
                self.store.delete_draft(&d.id).map_err(|e| e.to_string())?;
                report.resolved.push(nit_app::types::ResolvedNote {
                    path: d.path.clone(),
                    line: d.end,
                    body: d.body.clone(),
                });
            }
        }
        let saved = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        self.store
            .set_setting(&key, &saved)
            .map_err(|e| e.to_string())?;
        job.found = report.found;
        job.dropped.clone_from(&report.dropped);
        job.summary.clone_from(&report.summary);
        job.report = Some(Box::new(report));
        Ok(())
    }

    async fn finish(
        &self,
        finish: Finish,
        answer: Answer,
        job: &mut Job,
        parts: usize,
    ) -> Result<(), String> {
        let out = match (finish, answer) {
            // A review stopped before any answer is kept as one that found nothing.
            (Finish::Review(done), answer) => {
                let found = match answer {
                    Answer::Review(found) => found,
                    Answer::Other(_) => Merged::default(),
                };
                return self.review_done(*done, found, job, parts).await;
            }
            (finish, Answer::Other(out)) => (finish, out.unwrap_or(Value::Null)),
            (finish, Answer::Review(_)) => (finish, Value::Null),
        };
        let (finish, out) = out;
        match finish {
            Finish::Guide { patch, key } => {
                let chapters = serde_json::from_value::<crate::schema::Guide>(out)
                    .map_or_default(|g| g.chapters);
                if chapters.is_empty() {
                    return Err("AI didn't return a reading order.".into());
                }
                let placed = place_guide(&chapters, &changed_paths(&patch));
                let placed = serde_json::to_value(placed).map_err(|e| e.to_string())?;
                self.store
                    .set_setting(&key, &placed)
                    .map_err(|e| e.to_string())?;
            }
            Finish::Review(_) => {}
            Finish::Ask {
                at,
                anchor,
                question,
            } => {
                let answer = job.answer.trim();
                if answer.is_empty() {
                    return Ok(());
                }
                // An outdated conversation isn't continued: these lines start a new one.
                let same = |t: &AskThread| {
                    t.outdated != Some(true)
                        && t.path == at.path
                        && t.side == at.side
                        && t.start == at.start
                        && t.end == at.end
                };
                let asks = self.store.asks().map_err(|e| e.to_string())?;
                let mut thread = asks.into_iter().find(same).unwrap_or_else(|| AskThread {
                    id: nit_app::id::new_id(),
                    path: at.path.clone(),
                    side: at.side,
                    start: at.start,
                    end: at.end,
                    turns: Vec::new(),
                    session_id: None,
                    updated_at: 0,
                    anchor,
                    outdated: None,
                });
                let now = now_ms();
                thread.turns.push(AskTurn {
                    question,
                    answer: answer.to_owned(),
                    at: now,
                });
                thread.session_id = job.session_id.clone().or(thread.session_id);
                thread.updated_at = now;
                self.store.save_ask(&thread).map_err(|e| e.to_string())?;
            }
            Finish::Learn { path, links } => {
                let rules = serde_json::from_value::<crate::schema::Rules>(out)
                    .map_err(|e| e.to_string())?
                    .rules;
                let now = crate::history::read(&path).await?;
                let (text, added) = crate::history::written(&now, &rules, &links);
                if added > 0 {
                    tokio::fs::write(&path, text)
                        .await
                        .map_err(|e| format!("Couldn't write REVIEW.md: {e}"))?;
                }
                job.found = added;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::schema::Findings;

    /// A review in parts keeps what the parts that finished found, and says which didn't.
    #[test]
    fn a_part_that_failed_is_said_and_the_others_kept() {
        let parts = vec![
            vec!["a.ts".to_owned()],
            vec!["b.ts".to_owned(), "c.ts".to_owned()],
        ];
        let answer = serde_json::to_value(Findings {
            summary: "Fine.".into(),
            ..Findings::default()
        })
        .unwrap();
        let out = joined(
            &parts,
            vec![(0, Ok(Some(answer))), (1, Err("rate limited".into()))],
        )
        .unwrap()
        .unwrap();
        assert_eq!(out.answer.summary, "Fine.");
        assert_eq!(
            out.answer.unchecked[0].what,
            "Reviewer 2 of 2 (2 files) didn't finish: rate limited"
        );
        let none = joined(&parts, vec![(0, Err("a".into())), (1, Err("b".into()))]);
        assert_eq!(none.unwrap_err().text, "a");
        assert!(joined(&parts, vec![(0, Ok(None)), (1, Err("b".into()))])
            .unwrap()
            .is_none());
    }

    #[test]
    fn a_job_asked_for_a_shape_that_answers_nothing_failed() {
        let schema = json!({"type": "object"});
        assert_eq!(fitted(Some(&schema), None).unwrap_err(), NO_ANSWER);
        assert_eq!(fitted(None, None), Ok(None));
        assert_eq!(fitted(Some(&schema), Some(json!({}))), Ok(Some(json!({}))));
    }
}
