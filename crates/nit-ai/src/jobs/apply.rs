//! An apply pass: the reviewer's comments given to the agent to change the checkout, and the
//! outcomes it reports.

use std::sync::Arc;

use nit_agents::Access;
use nit_app::types::{now_ms, AgentRun, Draft, LiveEvent, RunState, Side};
use serde_json::Value;
use tokio::sync::watch;

use super::drive::{drive, Speech};
use super::job::fitted;
use super::setup::{failure_text, open_failure, Failed};
use super::{confine, Inner, Setup, Slot};
use crate::prompt::{attr, join, xml};
use crate::schema::Outcomes;
use crate::tools::Toolset;

const INSTRUCTIONS: &str = r#"You are applying a reviewer's comments to this checkout. Each comment sits on lines of one file.

For each comment:
- Make the smallest change that does what it asks, in the code's own style and within the rules in <guidelines>.
- To find code, use nit's tools (search for text or file names; symbol for a name's definition, uses and callers), then read it with read ("path:start-end"); make independent calls together in one turn.
- A <suggestion> is the exact replacement for its lines: apply its text as written.
- A question, or a comment you can't act on safely, gets its answer in the note and leaves the code as it is.
- Keep every other line as it is. You edit files; running commands and committing stay with the reviewer.

Done when every comment has an outcome: its id, "done", "skipped" or "question", and a one-sentence note on what you changed or why not."#;

fn outcomes_schema() -> Value {
    crate::schema::strict::<Outcomes>()
}

/// The drafts as the agent reads them: where, what the lines were, the comment, any suggestion.
pub(super) fn prompt_for(drafts: &[Draft]) -> String {
    let items: Vec<String> = drafts
        .iter()
        .map(|d| {
            let place = match (d.start, d.end) {
                (0, _) => "the whole file".to_owned(),
                (start, end) if start == end => format!("line {end}"),
                (start, end) => format!("lines {start}-{end}"),
            };
            let side = if d.side == Side::Deletions { " (removed in this change)" } else { "" };
            let lines = if d.anchor.is_empty() {
                String::new()
            } else {
                format!("\n<lines>\n{}\n</lines>", xml(&d.anchor.join("\n")))
            };
            let suggestion = d
                .suggestion
                .as_ref()
                .map_or_else(String::new, |s| format!("\n<suggestion>\n{}\n</suggestion>", xml(s)));
            format!(
                "<comment id=\"{}\" file=\"{}\" at=\"{place}{side}\">{lines}\n{}{suggestion}\n</comment>",
                d.id,
                attr(&d.path),
                xml(d.body.trim())
            )
        })
        .collect();
    format!(
        "Apply these {} review comments.\n\n{}",
        drafts.len(),
        items.join("\n\n")
    )
}

impl Inner {
    /// Applies the drafts, then records what changed.
    pub(super) async fn apply(
        self: Arc<Self>,
        mut run: AgentRun,
        drafts: Vec<Draft>,
        guidelines: String,
        tools: Option<(String, Toolset)>,
        setup: Result<Setup, Failed>,
        stopped: watch::Receiver<bool>,
    ) {
        let mut slot = Slot::of(&self);
        let mut keyed = false;
        slot.own_commands = Some(confine::OwnCommands::read(&self.root));
        let result = async {
            let setup = setup?;
            keyed = setup.keyed();
            let (_served, server) = self.serve_tools(tools);
            let resume = setup.resumable(run.session_id.as_deref());
            let config = self.config(
                &setup,
                Access::Edit,
                INSTRUCTIONS,
                server,
                Some(outcomes_schema()),
                resume,
            );
            let mut session = self
                .open(&setup, config)
                .await
                .map_err(|e| open_failure(setup.reviewer(), &e))?;
            let prompt = join(&[prompt_for(&drafts), guidelines]);
            let ended = drive(
                session.as_mut(),
                prompt,
                &self.root,
                Access::Edit,
                Speech::Narrate,
                stopped.clone(),
                |e| {
                    self.emit(e);
                },
            )
            .await
            .map_err(|e| e.to_string());
            if let Some(id) = session.native_id() {
                run.session_id = Some(setup.mark(id));
            }
            Ok::<_, Failed>((setup.reviewer(), ended?))
        }
        .await;
        let stop_asked = *stopped.borrow();
        match result {
            Ok((reviewer, ended)) => {
                // On a subscription nothing is billed per token: an estimate would only alarm.
                // With an API key it is real money, so it is shown.
                run.cost_usd = ended.cost_usd.filter(|_| keyed);
                if let Some(failure) = ended.failure.filter(|_| !ended.stopped) {
                    let Failed { text, needs } = failure_text(reviewer, &failure, keyed);
                    run.error = Some(text);
                    run.needs = needs;
                } else if ended.structured.is_some() || !ended.stopped {
                    // An answer out of the schema's shape is said; its outcomes are kept when
                    // they read as outcomes, all or none.
                    if let Err(why) = fitted(Some(&outcomes_schema()), ended.structured.clone()) {
                        run.error = Some(why);
                    }
                    let outcomes = ended
                        .structured
                        .and_then(|out| serde_json::from_value::<Outcomes>(out).ok())
                        .map_or_default(|o| o.outcomes);
                    run.outcomes = outcomes
                        .into_iter()
                        .filter(|o| run.drafts.contains(&o.id))
                        .collect();
                }
                run.state = RunState::ended(ended.stopped || stop_asked, run.error.as_deref());
            }
            Err(Failed { text, needs }) => {
                run.state = RunState::ended(stop_asked, Some(&text));
                if !stop_asked {
                    run.error = Some(text);
                    run.needs = needs;
                }
            }
        }
        self.keep(slot.own_commands.take());
        run.after = self.snapshots.take().await.ok();
        if let Some(after) = &run.after {
            run.files = self
                .snapshots
                .changed(&run.before, after)
                .await
                .unwrap_or_default();
        }
        run.ended_at = Some(now_ms());
        self.record(&run);
        slot.held = false;
        self.release(Some(&LiveEvent::Run { run }));
    }
}

#[cfg(test)]
mod tests {
    use nit_app::types::{Place, Side};

    use super::*;

    #[test]
    fn drafts_read_as_comments_with_their_lines_and_suggestion() {
        let at = Place {
            path: "src/a<b>.ts".into(),
            side: Side::Additions,
            start: 3,
            end: 4,
        };
        let draft = Draft {
            id: "d1".into(),
            suggestion: Some("x < y".into()),
            anchor: vec!["let a;".into(), "let b;".into()],
            ..Draft::written(at, " Use & here ".into())
        };
        assert_eq!(
            prompt_for(&[draft]),
            "Apply these 1 review comments.\n\n<comment id=\"d1\" file=\"src/a&lt;b>.ts\" at=\"lines 3-4\">\n<lines>\nlet a;\nlet b;\n</lines>\nUse &amp; here\n<suggestion>\nx &lt; y\n</suggestion>\n</comment>"
        );
    }
}
