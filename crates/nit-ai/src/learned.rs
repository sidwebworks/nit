//! What co-review learns from what the reviewer does with its proposals: whether each was
//! accepted as written, edited or dismissed, and why when the reviewer said, kept in nit's store
//! on this machine (`Store::record_outcome`). From those, the groups of findings the reviewer
//! keeps dismissing, which later co-reviews of the repository are told about. No agent is
//! asked: they are counted.
//!
//! A group is told only with evidence: two dismissed as wrong, or three dismissed in all, and
//! more dismissed than accepted, in the last 90 days. A minor group is told to raise fewer; an
//! important one is told to check harder, and is never silenced as a whole.

use std::collections::HashMap;
use std::path::Path;

use nit_app::store::{Fate, FindingGroup, Outcome};
use nit_app::types::{DismissReason, Draft, FindingKind, Proposal, Severity};
use serde::Serialize;

use crate::prompt::xml;
use crate::schema::{CommentLabel, STRUCTURE};

/// How long an outcome counts, in milliseconds: what the reviewer did three months ago says
/// little about the code now.
const COUNTS_FOR: i64 = 90 * DAY;
/// What the summary at the top counts back over.
const RECENT: i64 = 30 * DAY;
const DAY: i64 = 24 * 60 * 60 * 1000;
/// How many dismissals as wrong, or dismissals in all, before a group is told.
const WRONG_ENOUGH: usize = 2;
const DISMISSED_ENOUGH: usize = 3;
/// How many groups co-review is told about at most, how many Settings lists, and how many gists
/// each quotes.
const TOLD: usize = 8;
const LISTED: usize = 12;
const GISTS: usize = 3;
const GIST_CHARS: usize = 140;

/// What a save of a draft says about co-review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// What became of the proposal, in place of what was remembered of it.
    Record(Outcome),
    /// The proposal waits for the reviewer again: nothing became of it.
    Forget,
    /// Nothing new.
    Keep,
}

/// What saving `after` says about co-review, from the draft as nit had it `before`. A proposal
/// dismissed, or dismissed for another reason, is recorded; one taken is accepted when its words
/// are the co-review's and edited when they aren't; one brought back is forgotten.
#[must_use]
pub fn on_save(before: Option<&Draft>, after: &Draft, at: i64) -> Change {
    let was = before.and_then(|b| b.proposal.as_ref());
    match (&after.proposal, was, before) {
        (Some(now), was, _) if now.dismissed => {
            if was.is_some_and(|w| w.dismissed && w.reason == now.reason) {
                Change::Keep
            } else {
                Change::Record(outcome(after, now, Fate::Dismissed(now.reason), at))
            }
        }
        (Some(_), Some(was), _) if !was.dismissed => Change::Keep,
        (Some(_), _, _) => Change::Forget,
        (None, Some(was), Some(before)) => {
            let same = before.body == after.body && before.suggestion == after.suggestion;
            let fate = if same { Fate::Accepted } else { Fate::Edited };
            Change::Record(outcome(before, was, fate, at))
        }
        (None, _, _) => Change::Keep,
    }
}

/// A draft deleted: a proposal still waiting counts as dismissed, with no reason. One dismissed
/// already keeps its outcome, and the reviewer's own comment says nothing about co-review.
#[must_use]
pub fn on_delete(d: &Draft, at: i64) -> Option<Outcome> {
    let proposal = d.proposal.as_ref().filter(|p| !p.dismissed)?;
    Some(outcome(d, proposal, Fate::Dismissed(None), at))
}

/// The proposal `d` as an outcome: its kind of finding, and its first sentence.
fn outcome(d: &Draft, proposal: &Proposal, fate: Fate, at: i64) -> Outcome {
    let (label, rest) = CommentLabel::split(&d.body);
    // A comment on how the change is built is learned apart from the bugs.
    let label = if proposal.kind == Some(FindingKind::Structure) {
        STRUCTURE.to_owned()
    } else {
        label.map_or_else(String::new, |l| l.word().to_owned())
    };
    let path = Path::new(&d.path);
    let file_kind = path.extension().map_or_else(
        || {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        },
        |e| format!(".{}", e.to_string_lossy()),
    );
    Outcome {
        draft: d.id.clone(),
        fate,
        label,
        severity: match proposal.severity {
            Severity::Important => "important",
            Severity::Nit => "nit",
        }
        .into(),
        gist: gist(rest),
        file_kind,
        at,
    }
}

/// A body's first sentence, on one line and at most [`GIST_CHARS`] long.
fn gist(body: &str) -> String {
    let line = body.trim().lines().next().unwrap_or_default().trim();
    let end = line
        .char_indices()
        .find(|&(i, c)| {
            matches!(c, '.' | '?' | '!') && line[i + 1..].starts_with(char::is_whitespace)
        })
        .map_or(line.len(), |(i, c)| i + c.len_utf8());
    let sentence = &line[..end];
    if sentence.chars().count() <= GIST_CHARS {
        return sentence.to_owned();
    }
    let cut: String = sentence.chars().take(GIST_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

/// What co-review has learned in a repository, for Settings to show and the co-review prompt
/// to carry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Learned {
    /// The groups of findings the reviewer dismissed, the ones co-review is told about first.
    pub groups: Vec<Group>,
    /// Exactly what the co-review prompt carries: empty when it is told nothing.
    pub prompt: String,
    /// How many proposals were dismissed, of those that count.
    pub dismissed: usize,
    /// What became of the proposals of the last 30 days.
    pub recent: Recent,
}

/// One group of findings the reviewer dismissed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "LearnedGroup")
)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub group: FindingGroup,
    /// The group's kind, as the page names it: `Issues`, `Blocking issues`, `Structure comments`.
    pub kind: String,
    /// The group in a sentence: what it is, what became of it, and what it said.
    pub text: String,
    /// Up to three of what its dismissals said, with how many times each was said.
    pub examples: Vec<Example>,
    /// Why co-review does not use this group yet; `None` when it is told about it.
    pub next: Option<String>,
    /// Whether co-review is told about it: it has the evidence it needs.
    pub told: bool,
    /// Dismissed, other than as already handled; and of those, as wrong.
    pub dismissed: usize,
    pub wrong: usize,
    /// Accepted, as written or edited.
    pub accepted: usize,
}

/// One thing a group's dismissed findings said, and how many of them said it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "LearnedExample")
)]
#[serde(rename_all = "camelCase")]
pub struct Example {
    pub text: String,
    pub count: usize,
}

/// What became of a repository's proposals of late: taken as written, edited, or dismissed, and
/// of those, as wrong.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "RecentOutcomes")
)]
#[serde(rename_all = "camelCase")]
pub struct Recent {
    pub accepted: usize,
    pub edited: usize,
    pub dismissed: usize,
    pub wrong: usize,
}

/// What the outcomes of a repository's proposals (newest first, as the store gives them) teach,
/// at `now`.
#[must_use]
pub fn learned(outcomes: &[Outcome], now: i64) -> Learned {
    let counting: Vec<&Outcome> = outcomes
        .iter()
        .filter(|o| now - o.at <= COUNTS_FOR)
        .collect();
    let mut tally: Vec<(FindingGroup, Tally)> = Vec::new();
    for o in &counting {
        let group = o.group();
        let at = tally
            .iter()
            .position(|(g, _)| *g == group)
            .unwrap_or_else(|| {
                tally.push((group, Tally::default()));
                tally.len() - 1
            });
        tally[at].1.add(o);
    }
    let mut groups: Vec<Group> = tally
        .into_iter()
        .filter(|(_, t)| t.dismissed() > 0)
        .map(|(group, t)| Group {
            text: line(&group, &t),
            kind: kind_name(&group.label),
            examples: examples(&t),
            next: next(&t),
            told: t.told(),
            dismissed: t.dismissed(),
            wrong: t.wrong,
            accepted: t.accepted,
            group,
        })
        .collect();
    // Stable: groups as often dismissed keep the order of their newest outcome.
    groups.sort_by_key(|g| (!g.told, std::cmp::Reverse(g.dismissed)));
    groups.truncate(LISTED);
    let prompt = prompt(&groups);
    let mut recent = Recent::default();
    for o in counting.iter().filter(|o| now - o.at <= RECENT) {
        match o.fate {
            Fate::Accepted => recent.accepted += 1,
            Fate::Edited => recent.edited += 1,
            Fate::Dismissed(reason) => {
                recent.dismissed += 1;
                recent.wrong += usize::from(reason == Some(DismissReason::Wrong));
            }
        }
    }
    Learned {
        groups,
        prompt,
        dismissed: counting
            .iter()
            .filter(|o| matches!(o.fate, Fate::Dismissed(_)))
            .count(),
        recent,
    }
}

/// What became of one group's proposals.
#[derive(Debug, Default)]
struct Tally<'a> {
    wrong: usize,
    noise: usize,
    unsaid: usize,
    accepted: usize,
    /// The gists of its dismissals that count, newest first.
    gists: Vec<&'a str>,
}

impl<'a> Tally<'a> {
    fn add(&mut self, o: &'a Outcome) {
        match o.fate {
            Fate::Accepted | Fate::Edited => self.accepted += 1,
            // Handled elsewhere says nothing about co-review.
            Fate::Dismissed(Some(DismissReason::Handled)) => return,
            Fate::Dismissed(Some(DismissReason::Wrong)) => self.wrong += 1,
            Fate::Dismissed(Some(DismissReason::Noise)) => self.noise += 1,
            Fate::Dismissed(None) => self.unsaid += 1,
        }
        if matches!(o.fate, Fate::Dismissed(_)) && !o.gist.is_empty() {
            self.gists.push(&o.gist);
        }
    }

    fn dismissed(&self) -> usize {
        self.wrong + self.noise + self.unsaid
    }

    /// Enough dismissed to tell co-review, and more dismissed than wanted.
    fn told(&self) -> bool {
        (self.wrong >= WRONG_ENOUGH || self.dismissed() >= DISMISSED_ENOUGH)
            && self.dismissed() > self.accepted
    }
}

fn kind_name(label: &str) -> String {
    match label {
        STRUCTURE => "Structure comments".to_owned(),
        other => {
            let noun = CommentLabel::named(other).map_or("finding", CommentLabel::noun);
            let mut chars = noun.chars();
            chars.next().map_or_else(String::new, |first| {
                format!("{}{}s", first.to_uppercase(), chars.as_str())
            })
        }
    }
}

/// Up to [`GISTS`] of the group's dismissals' gists, the most said first.
fn examples(t: &Tally<'_>) -> Vec<Example> {
    most(t.gists.iter().copied())
        .into_iter()
        .take(GISTS)
        .map(|(text, count)| Example {
            text: text.to_owned(),
            count,
        })
        .collect()
}

/// What the group still needs before co-review is told about it; `None` once it is told.
fn next(t: &Tally<'_>) -> Option<String> {
    if t.told() {
        return None;
    }
    if t.wrong < WRONG_ENOUGH && t.dismissed() < DISMISSED_ENOUGH {
        let wrong = WRONG_ENOUGH - t.wrong;
        let dismissed = DISMISSED_ENOUGH - t.dismissed();
        let noun = |n: usize| if n == 1 { "dismissal" } else { "dismissals" };
        return Some(format!(
            "Needs {wrong} more {} marked wrong, or {dismissed} more {}",
            noun(wrong),
            noun(dismissed)
        ));
    }
    Some(format!(
        "Needs more dismissals than acceptances: {} dismissed, {} accepted",
        t.dismissed(),
        t.accepted
    ))
}

fn line(group: &FindingGroup, t: &Tally<'_>) -> String {
    let kind = kind_name(&group.label);
    let severity = if group.severity == "important" {
        "important"
    } else {
        "minor"
    };
    let file = match group.file_kind.as_str() {
        "" => String::new(),
        ext if ext.starts_with('.') => format!(" in {ext} files"),
        name => format!(" in {name}"),
    };
    let wrong = match t.wrong {
        0 => String::new(),
        n if n == t.dismissed() => ", all as wrong".to_owned(),
        n => format!(", {n} as wrong"),
    };
    let accepted = match t.accepted {
        0 => String::new(),
        n => format!("; accepted {n}"),
    };
    let gists: Vec<String> = most(t.gists.iter().copied())
        .into_iter()
        .take(GISTS)
        .map(|(g, count)| {
            if count > 1 {
                format!("\"{g}\" ({count}×)")
            } else {
                format!("\"{g}\"")
            }
        })
        .collect();
    let like = if gists.is_empty() {
        String::new()
    } else {
        format!(". Like {}", gists.join("; "))
    };
    format!(
        "{kind} ({severity}){file}: dismissed {}{wrong}{accepted}{like}",
        t.dismissed()
    )
}

/// Each distinct value with how many times it came, the most first, then in the order they came.
fn most<'a>(values: impl Iterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for v in values {
        if let Some(&i) = at.get(v) {
            counts[i].1 += 1;
        } else {
            at.insert(v, counts.len());
            counts.push((v, 1));
        }
    }
    counts.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    counts
}

/// What the co-review prompt carries: the groups it is told about, minor ones to raise fewer of
/// and important ones to check harder, and what to do with each; empty when none is told.
fn prompt(groups: &[Group]) -> String {
    let told: Vec<&Group> = groups.iter().filter(|g| g.told).take(TOLD).collect();
    let (important, minor): (Vec<&Group>, Vec<&Group>) = told
        .into_iter()
        .partition(|g| g.group.severity == "important");
    let part = |tag: &str, of: &[&Group]| {
        if of.is_empty() {
            return String::new();
        }
        let lines: Vec<String> = of.iter().map(|g| xml(&g.text)).collect();
        format!("<{tag}>\n{}\n</{tag}>\n", lines.join("\n"))
    };
    let mut said = Vec::new();
    if !minor.is_empty() {
        said.push("Raise one like those in <raise-fewer> only when it clearly matters.");
    }
    if !important.is_empty() {
        said.push("Those in <check-harder> are important findings the reviewer dismissed: before raising one like them, walk its trigger through the code and read its evidence again, and raise it only when it holds.");
    }
    if said.is_empty() {
        return String::new();
    }
    format!(
        "<dismissed-before>\n{}{}</dismissed-before>\nThe reviewer dismissed findings of the kinds in <dismissed-before> in this repository before. {}",
        part("raise-fewer", &minor),
        part("check-harder", &important),
        said.join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nit_app::types::{Place, Side, Verdict};

    const NOW: i64 = 1_000 * DAY;

    fn proposed(path: &str, body: &str, severity: Severity) -> Draft {
        let at = Place {
            path: path.into(),
            side: Side::Additions,
            start: 1,
            end: 1,
        };
        let proposal = Proposal::new(Verdict::Confirmed, severity);
        Draft {
            id: "d".into(),
            ..Draft::proposed(at, Vec::new(), body.into(), proposal)
        }
    }

    fn dismissed(d: &Draft, reason: Option<DismissReason>) -> Draft {
        let mut d = d.clone();
        if let Some(p) = d.proposal.as_mut() {
            p.dismissed = true;
            p.reason = reason;
        }
        d
    }

    fn taken(d: &Draft, body: &str) -> Draft {
        Draft {
            proposal: None,
            body: body.into(),
            ..d.clone()
        }
    }

    fn fate(c: &Change) -> Option<Fate> {
        match c {
            Change::Record(o) => Some(o.fate),
            _ => None,
        }
    }

    fn one(draft: &str, label: &str, severity: &str, file_kind: &str, fate: Fate) -> Outcome {
        Outcome {
            draft: draft.into(),
            fate,
            label: label.into(),
            severity: severity.into(),
            gist: format!("Gist {label}."),
            file_kind: file_kind.into(),
            at: NOW,
        }
    }

    fn many(n: usize, label: &str, severity: &str, fate: Fate) -> Vec<Outcome> {
        (0..n)
            .map(|i| one(&format!("{label}{i}"), label, severity, ".ts", fate))
            .collect()
    }

    const UNSAID: Fate = Fate::Dismissed(None);
    const WRONG: Fate = Fate::Dismissed(Some(DismissReason::Wrong));

    #[test]
    fn a_dismissal_keeps_its_kind_its_first_sentence_and_its_reason() {
        let d = proposed(
            "src/pay.ts",
            "nit: Rename `amt` to `amount`. It reads better.\nMore here.",
            Severity::Nit,
        );
        let wrong = dismissed(&d, Some(DismissReason::Wrong));
        let Change::Record(o) = on_save(Some(&d), &wrong, 7) else {
            panic!("a dismissal is recorded");
        };
        assert_eq!(
            o,
            Outcome {
                draft: "d".into(),
                fate: WRONG,
                label: "nit".into(),
                severity: "nit".into(),
                gist: "Rename `amt` to `amount`.".into(),
                file_kind: ".ts".into(),
                at: 7,
            }
        );
        let unlabelled = proposed("Makefile", "Version 1.2 is old", Severity::Important);
        let o = on_delete(&unlabelled, 0).unwrap();
        assert_eq!((o.label.as_str(), o.severity.as_str()), ("", "important"));
        assert_eq!(
            o.gist, "Version 1.2 is old",
            "a dot inside a word ends no sentence"
        );
        assert_eq!((o.file_kind.as_str(), o.fate), ("Makefile", UNSAID));
    }

    #[test]
    fn a_proposal_taken_is_accepted_in_its_own_words_and_edited_in_others() {
        let d = proposed("a.ts", "issue: It breaks.", Severity::Important);
        assert_eq!(
            fate(&on_save(Some(&d), &taken(&d, "issue: It breaks."), 0)),
            Some(Fate::Accepted)
        );
        let edited = on_save(Some(&d), &taken(&d, "issue: It breaks on empty input."), 0);
        assert_eq!(fate(&edited), Some(Fate::Edited));
        let Change::Record(o) = edited else { panic!() };
        assert_eq!(o.gist, "It breaks.", "learned as co-review wrote it");
        // Once taken it is the reviewer's: changing it again teaches nothing.
        let mine = taken(&d, "issue: mine");
        assert_eq!(
            on_save(Some(&mine), &taken(&d, "issue: mine, again"), 0),
            Change::Keep
        );
        assert_eq!(on_delete(&mine, 0), None);
    }

    #[test]
    fn a_proposal_brought_back_waits_again_and_one_saved_as_it_was_is_nothing_new() {
        let d = proposed("a.ts", "issue: It breaks.", Severity::Important);
        let gone = dismissed(&d, None);
        assert_eq!(on_save(Some(&gone), &d, 0), Change::Forget, "restored");
        let accepted = taken(&d, "issue: It breaks.");
        assert_eq!(
            on_save(Some(&accepted), &d, 0),
            Change::Forget,
            "taken back"
        );
        assert_eq!(on_save(Some(&d), &d, 0), Change::Keep);
        assert_eq!(on_save(Some(&gone), &gone, 0), Change::Keep);
        let why = dismissed(&d, Some(DismissReason::Noise));
        assert_eq!(
            fate(&on_save(Some(&gone), &why, 0)),
            Some(Fate::Dismissed(Some(DismissReason::Noise))),
            "a reason given later"
        );
        assert_eq!(on_delete(&gone, 0), None, "dismissed already");
        let mine = Draft {
            proposal: None,
            ..d
        };
        assert_eq!(on_save(None, &mine, 0), Change::Keep);
    }

    #[test]
    fn a_dismissed_structure_proposal_is_learned_as_its_own_kind() {
        let mut d = proposed(
            "src/pay.ts",
            "suggestion: Split pay into convert and charge.",
            Severity::Nit,
        );
        if let Some(p) = d.proposal.as_mut() {
            p.kind = Some(FindingKind::Structure);
        }
        assert_eq!(on_delete(&d, 5).unwrap().label, "structure");
    }

    #[test]
    fn a_long_gist_is_cut_to_140_characters() {
        let long = format!("issue: {}", "é".repeat(300));
        let o = on_delete(&proposed("a.rs", &long, Severity::Important), 0).unwrap();
        assert_eq!(o.gist.chars().count(), GIST_CHARS);
        assert!(o.gist.ends_with('…'));
    }

    #[test]
    fn one_dismissal_teaches_nothing_two_as_wrong_or_three_in_all_do() {
        let none = learned(&many(2, "nit", "nit", UNSAID), NOW);
        assert_eq!(none.groups.len(), 1, "listed");
        assert!(!none.groups[0].told);
        assert_eq!(none.groups[0].kind, "Nitpicks");
        assert_eq!(
            none.groups[0].examples,
            [Example {
                text: "Gist nit.".into(),
                count: 2,
            }]
        );
        assert_eq!(
            none.groups[0].next.as_deref(),
            Some("Needs 2 more dismissals marked wrong, or 1 more dismissal")
        );
        assert_eq!(none.prompt, "");
        let told = learned(&many(2, "nit", "nit", WRONG), NOW);
        assert!(told.groups[0].told);
        assert_eq!(told.groups[0].next, None);
        assert!(learned(&many(3, "nit", "nit", UNSAID), NOW).groups[0].told);
    }

    #[test]
    fn what_was_accepted_outweighs_and_what_was_handled_says_nothing() {
        let mut all = many(3, "nit", "nit", UNSAID);
        all.extend(many(3, "nit", "nit", Fate::Edited));
        let learnt = learned(&all, NOW);
        assert!(!learnt.groups[0].told, "wanted as often as not");
        assert_eq!(learnt.groups[0].accepted, 3);
        assert_eq!(
            learnt.groups[0].next.as_deref(),
            Some("Needs more dismissals than acceptances: 3 dismissed, 3 accepted")
        );
        let handled = Fate::Dismissed(Some(DismissReason::Handled));
        assert_eq!(learned(&many(5, "nit", "nit", handled), NOW).groups, []);
    }

    #[test]
    fn outcomes_older_than_90_days_count_for_nothing() {
        let old: Vec<Outcome> = many(3, "nit", "nit", WRONG)
            .into_iter()
            .map(|o| Outcome {
                at: NOW - 91 * DAY,
                ..o
            })
            .collect();
        assert_eq!(learned(&old, NOW), Learned::default());
    }

    #[test]
    fn a_group_is_its_label_severity_and_kind_of_file() {
        let mut all = many(2, "nit", "nit", UNSAID);
        all.push(one("x", "nit", "nit", ".rs", UNSAID));
        let learnt = learned(&all, NOW);
        assert_eq!(learnt.groups.len(), 2);
        assert!(
            !learnt.groups.iter().any(|g| g.told),
            "two and one, not three"
        );
    }

    #[test]
    fn minor_groups_raise_fewer_and_important_ones_check_harder() {
        let mut all = many(3, "nit", "nit", UNSAID);
        all.extend(many(2, "issue", "important", WRONG));
        all.push(one(
            "y",
            "issue",
            "important",
            ".ts",
            Fate::Dismissed(Some(DismissReason::Noise)),
        ));
        let learnt = learned(&all, NOW);
        assert_eq!(
            learnt.groups.iter().map(|g| g.text.as_str()).collect::<Vec<_>>(),
            [
                "Nitpicks (minor) in .ts files: dismissed 3. Like \"Gist nit.\" (3×)",
                "Issues (important) in .ts files: dismissed 3, 2 as wrong. Like \"Gist issue.\" (3×)",
            ]
        );
        assert_eq!(
            learnt.prompt,
            "<dismissed-before>\n<raise-fewer>\nNitpicks (minor) in .ts files: dismissed 3. Like \"Gist nit.\" (3×)\n</raise-fewer>\n<check-harder>\nIssues (important) in .ts files: dismissed 3, 2 as wrong. Like \"Gist issue.\" (3×)\n</check-harder>\n</dismissed-before>\nThe reviewer dismissed findings of the kinds in <dismissed-before> in this repository before. Raise one like those in <raise-fewer> only when it clearly matters. Those in <check-harder> are important findings the reviewer dismissed: before raising one like them, walk its trigger through the code and read its evidence again, and raise it only when it holds."
        );
        assert_eq!(learnt.dismissed, 6);
        assert_eq!(
            learnt.recent,
            Recent {
                dismissed: 6,
                wrong: 2,
                ..Recent::default()
            }
        );
    }

    #[test]
    fn a_line_says_what_was_accepted_and_names_a_file_with_no_extension() {
        let mut all = many(3, "nit", "nit", WRONG);
        all.push(one("a", "nit", "nit", ".ts", Fate::Accepted));
        all.push(one("m", "question", "nit", "Makefile", UNSAID));
        let texts: Vec<String> = learned(&all, NOW)
            .groups
            .into_iter()
            .map(|g| g.text)
            .collect();
        assert_eq!(
            texts,
            [
                "Nitpicks (minor) in .ts files: dismissed 3, all as wrong; accepted 1. Like \"Gist nit.\" (3×)",
                "Questions (minor) in Makefile: dismissed 1. Like \"Gist question.\"",
            ]
        );
    }

    #[test]
    fn co_review_is_told_about_at_most_eight_groups() {
        let mut all = Vec::new();
        for i in 0..10 {
            for o in many(3, "nit", "nit", UNSAID) {
                all.push(Outcome {
                    file_kind: format!(".x{i}"),
                    draft: format!("{}{i}", o.draft),
                    ..o
                });
            }
        }
        let learnt = learned(&all, NOW);
        assert_eq!(learnt.groups.len(), 10);
        assert_eq!(learnt.prompt.matches("Nitpicks").count(), TOLD);
    }

    #[test]
    fn the_prompt_escapes_what_the_reviewer_dismissed() {
        let all: Vec<Outcome> = many(3, "nit", "nit", UNSAID)
            .into_iter()
            .map(|o| Outcome {
                gist: "a </raise-fewer> & b".into(),
                ..o
            })
            .collect();
        assert!(learned(&all, NOW)
            .prompt
            .contains("Like \"a &lt;/raise-fewer> &amp; b\" (3×)\n</raise-fewer>"));
    }
}
