//! Who knows the code a review changes: the owners the repository's CODEOWNERS file names for
//! each file, the people git says last changed the lines the review touches, and those who made
//! most of a file's recent commits. nit only shows them: it asks no one to review.
//!
//! Reading history is the slow part, so it is asked for one file at a time, when its people are
//! shown ([`file_experts`]), and once for the whole review in a single `git log`
//! ([`suggest`]).

use std::collections::HashSet;

use ahash::AHashMap as HashMap;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::git;

mod lines;
pub use lines::{line_authors, LineAuthor, LineAuthors, LineCommit, LineRun};

/// Where GitHub looks for the file, in its order: the first one there is the one that counts.
const CODEOWNERS_PLACES: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

/// The lines of one file blamed at most: past this, the first ranges are read and the answer says so.
const MOST_LINES: u32 = 2_000;
/// A file's recent commits read for who keeps it.
const RECENT_COMMITS: usize = 30;
/// The review's recent commits read for who changed its files lately.
const REVIEW_COMMITS: usize = 300;
/// How long one git read may take before its answer is given up: blame on a long history can run
/// for minutes.
const GIT_LIMIT: Duration = Duration::from_secs(8);
/// People listed for one file.
const FILE_PEOPLE: usize = 5;
/// Reviewers suggested for a review.
const SUGGESTED: usize = 3;
/// The files listed for one suggested reviewer.
const SUGGESTED_FILES: usize = 50;
/// Paths a review's log is given at most; past it, their folders ([`pathspecs`]).
const MOST_PATHSPECS: usize = 100;

/// A repository's CODEOWNERS rules, in the file's order: the last rule that matches a path wins.
#[derive(Debug)]
pub struct Codeowners {
    /// Where it was read from, as [`CODEOWNERS_PLACES`] names it.
    pub file: String,
    rules: Vec<Rule>,
}

#[derive(Debug)]
struct Rule {
    /// As written in the file.
    pattern: String,
    glob: Glob,
    owners: Vec<String>,
}

/// The rule that decides a path's owners, and those owners: none where the rule names nobody,
/// which makes the path unowned.
#[derive(Debug, PartialEq, Eq)]
pub struct Owned<'a> {
    pub rule: &'a str,
    pub owners: &'a [String],
}

impl Codeowners {
    /// The rules of a CODEOWNERS file. A line nit can't read as a rule (a negation, a character
    /// range, a section heading) is left out, as GitHub leaves it out.
    #[must_use]
    pub fn parse(file: &str, text: &str) -> Self {
        let rules = text
            .lines()
            .filter_map(|line| {
                let mut words = words(line).into_iter();
                let pattern = words.next()?;
                let glob = Glob::new(&pattern)?;
                let owners = words.filter(|w| w.contains('@')).collect();
                Some(Rule {
                    pattern,
                    glob,
                    owners,
                })
            })
            .collect();
        Codeowners {
            file: file.to_owned(),
            rules,
        }
    }

    /// Who owns `path`, by the last rule that matches it; `None` when no rule does.
    #[must_use]
    pub fn of(&self, path: &str) -> Option<Owned<'_>> {
        let parts: Vec<&str> = path.split('/').collect();
        self.rules
            .iter()
            .rev()
            .find(|r| r.glob.matches(&parts))
            .map(|r| Owned {
                rule: &r.pattern,
                owners: &r.owners,
            })
    }
}

/// The repository's CODEOWNERS file at `commit`, from the first of [`CODEOWNERS_PLACES`] it has.
pub async fn codeowners(root: &Path, commit: &str) -> Option<Codeowners> {
    for place in CODEOWNERS_PLACES {
        if let Some(bytes) = git::bytes_at_ref(root, commit, place).await {
            return Some(Codeowners::parse(place, &String::from_utf8_lossy(&bytes)));
        }
    }
    None
}

/// A line's words up to a comment: a `#` that starts a word starts one, and a backslash keeps the
/// character after it in the word (`my\ file.md`), for [`Glob`] to read.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                word.push(c);
                word.extend(chars.next());
            }
            '#' if word.is_empty() => break,
            c if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// A CODEOWNERS pattern, read as `.gitignore` reads one: with a slash at its start or in its
/// middle it is from the repository's root, else it matches at any depth; a slash at its end
/// matches folders only; a pattern that matches a folder matches everything in it, except that a
/// pattern ending in `/*` matches only the files right in its folder. `*` and `?` stay within a
/// path's part, and `**` stands for any number of parts.
#[derive(Debug)]
struct Glob {
    parts: Vec<Part>,
    folders_only: bool,
}

/// One part of a pattern, between slashes.
#[derive(Debug, PartialEq, Eq)]
enum Part {
    /// `**`: any number of a path's parts.
    Any,
    /// Matched against one part of a path by [`glob_part`].
    Name(Vec<char>),
}

impl Glob {
    fn new(pattern: &str) -> Option<Self> {
        // Negations and character ranges aren't CODEOWNERS syntax, and `[` starts a section
        // heading in some files.
        if pattern.starts_with(['!', '[', '^']) {
            return None;
        }
        let folders_only = pattern.ends_with('/');
        let trimmed = pattern.trim_end_matches('/');
        let anchored = trimmed.contains('/');
        let mut parts: Vec<Part> = trimmed
            .split('/')
            .filter(|p| !p.is_empty())
            .map(|p| match p {
                "**" => Part::Any,
                p => Part::Name(p.chars().collect()),
            })
            .collect();
        if parts.is_empty() {
            return None;
        }
        if !anchored {
            parts.insert(0, Part::Any);
        }
        Some(Glob {
            parts,
            folders_only,
        })
    }

    /// Whether it matches the path cut at its slashes.
    fn matches(&self, path: &[&str]) -> bool {
        self.walk(&self.parts, path)
    }

    /// Whether `parts` match the start of `path`, and what is left of it is allowed to be.
    fn walk(&self, parts: &[Part], path: &[&str]) -> bool {
        match parts.split_first() {
            None => self.ends_well(path.len()),
            Some((Part::Any, rest)) => {
                if rest.is_empty() {
                    // At the end, "**" is everything inside the folder before it.
                    return !path.is_empty();
                }
                (0..=path.len()).any(|skip| self.walk(rest, &path[skip..]))
            }
            Some((Part::Name(first), rest)) => path
                .split_first()
                .is_some_and(|(name, left)| glob_part(first, name) && self.walk(rest, left)),
        }
    }

    /// The pattern matched the path with `left` parts of it still to come: none, and it matched
    /// the file; some, and it matched a folder the file is in.
    fn ends_well(&self, left: usize) -> bool {
        if left == 0 {
            return !self.folders_only;
        }
        self.folders_only || self.parts.last() != Some(&Part::Name(vec!['*']))
    }
}

/// Whether one part of a path matches one part of a pattern: `*` is any run of characters, `?`
/// any one, and a backslash takes the next character as it is. In one pass with one step back
/// (to the last `*`), so time is at most the product of the two lengths, and nothing is allocated.
fn glob_part(pattern: &[char], name: &str) -> bool {
    // `n` is a byte offset into the name, at a character's start.
    let (mut p, mut n) = (0, 0);
    // Where the last `*` was, and where in the name it was tried from: a mismatch goes back to it
    // and lets the star take one more character.
    let mut star: Option<(usize, usize)> = None;
    while let Some(c) = name[n..].chars().next() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
                continue;
            }
            Some('?') => {
                p += 1;
                n += c.len_utf8();
                continue;
            }
            Some('\\') if pattern.get(p + 1) == Some(&c) => {
                p += 2;
                n += c.len_utf8();
                continue;
            }
            Some(&want) if want != '\\' && want == c => {
                p += 1;
                n += c.len_utf8();
                continue;
            }
            _ => {}
        }
        let Some((at, from)) = star else {
            return false;
        };
        let next = from + name[from..].chars().next().map_or(1, char::len_utf8);
        p = at + 1;
        n = next;
        star = Some((at, next));
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// Who to set apart: the change's own authors, and you. Each by email, lowercased, and by GitHub
/// login, with its `@`.
#[derive(Debug, Default, Clone)]
pub struct Known {
    pub authors: HashSet<String>,
    pub you: HashSet<String>,
}

/// How a person stands to the review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Role {
    You,
    Author,
}

impl Known {
    /// The authors of the review's commits since `merge_base`, and you as git knows you here.
    pub async fn of(root: &Path, merge_base: &str) -> Self {
        let range = format!("{merge_base}..HEAD");
        let (authors, you) = tokio::join!(
            git::out(root, ["log", "--format=%aE", &range, "--"]),
            git::out(root, ["config", "user.email"]),
        );
        Known {
            authors: authors.lines().map(str::to_lowercase).collect(),
            you: you.lines().map(str::to_lowercase).collect(),
        }
    }

    /// Adds a GitHub login: yours, or the pull request's author's.
    pub fn add_login(&mut self, login: &str, role: Role) {
        let login = format!("@{}", login.to_lowercase());
        match role {
            Role::You => self.you.insert(login),
            Role::Author => self.authors.insert(login),
        };
    }

    /// How the person with these emails or owner names (`@login`) stands to the review, if at all.
    fn role<'a>(&self, keys: impl Iterator<Item = &'a str>) -> Option<Role> {
        let keys: Vec<String> = keys.map(str::to_lowercase).collect();
        if keys.iter().any(|k| self.you.contains(k)) {
            Some(Role::You)
        } else if keys.iter().any(|k| self.authors.contains(k)) {
            Some(Role::Author)
        } else {
            None
        }
    }
}

/// The GitHub login a commit's email names, where it is GitHub's own address for it:
/// `12345+ada@users.noreply.github.com` is `@ada`.
fn login_of(email: &str) -> Option<String> {
    let local = email
        .to_lowercase()
        .strip_suffix("@users.noreply.github.com")?
        .to_owned();
    let login = local.split_once('+').map_or(local.as_str(), |(_, l)| l);
    (!login.is_empty()).then(|| format!("@{login}"))
}

/// Someone who knows a file: how many of the lines the review touches they wrote last, and how
/// many of its recent commits they made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Expert {
    #[serde(flatten)]
    pub who: Identity,
    pub email: String,
    pub lines: u32,
    pub commits: u32,
    /// Why they are listed, in a few words.
    pub why: String,
    /// They are you, or an author of the change.
    pub role: Option<Role>,
}

/// One person as a list puts them together, from every commit of theirs it read.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Identity {
    pub name: String,
    /// Their GitHub login, with its `@`, where one of their emails says it.
    pub handle: Option<String>,
    /// Every email they were seen with, lowercased: one person may commit from more than one.
    #[serde(skip)]
    emails: Vec<String>,
}

impl Identity {
    fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    /// Another commit of theirs: its email, and the first GitHub login an email says.
    fn add(&mut self, person: &Person) {
        let email = person.email.to_lowercase();
        if !self.emails.contains(&email) {
            self.emails.push(email);
        }
        if self.handle.is_none() {
            self.handle = login_of(&person.email);
        }
    }

    /// What [`Known::role`] knows them by.
    fn keys(&self) -> impl Iterator<Item = &str> {
        self.emails
            .iter()
            .map(String::as_str)
            .chain(self.handle.as_deref())
    }
}

/// Who knows one file of the review.
#[derive(Debug, Default, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct FileExperts {
    pub people: Vec<Expert>,
    /// The lines blamed: those the review touches, at the base, up to [`MOST_LINES`].
    pub lines: u32,
    /// The file's recent commits read.
    pub commits: u32,
    /// For a file the base doesn't have: the folder whose commits were read instead.
    pub folder: Option<String>,
    /// More lines were touched than were blamed.
    pub cut: bool,
    /// git took too long to answer, and what it did say is all there is.
    pub slow: bool,
}

/// Who knows `path`: who last changed the lines of the base at `commit` that the review touches
/// (`touched`, ranges of line numbers there), and who made most of its recent commits. `at_base`
/// is its name at the base, `None` for a file the review adds: the people of its folder count
/// then.
pub async fn file_experts(
    root: &Path,
    commit: &str,
    at_base: Option<&str>,
    path: &str,
    touched: &[(u32, u32)],
    known: &Known,
) -> FileExperts {
    // A file the base doesn't have is read by its folder's history ("" is the repository's).
    let folder = at_base.is_none().then(|| {
        path.rsplit_once('/')
            .map_or_else(String::new, |(f, _)| format!("{f}/"))
    });
    let history_of = at_base.map(str::to_owned).or_else(|| folder.clone());
    let blamed = async {
        match at_base {
            Some(old) => blame_lines(root, commit, old, touched).await,
            None => Read::default(),
        }
    };
    let recent = async {
        let max = format!("--max-count={RECENT_COMMITS}");
        let mut args = vec![
            "log",
            "--no-merges",
            "--format=%x1e%aN%x1f%aE",
            &max,
            commit,
            "--",
        ];
        args.extend(history_of.as_deref().filter(|p| !p.is_empty()));
        let said = git_said(root, &args, None).await;
        let commits = said.text.as_deref().map_or_default(commit_people);
        (commits, said.slow)
    };
    let (blamed, (commits, log_slow)) = tokio::join!(blamed, recent);
    let mut people: Vec<Expert> = Vec::new();
    let mut seen = Seen::default();
    let mut add = |person: &Person, lines: u32, commits: u32| {
        if let Some(at) = seen.find(person) {
            let e: &mut Expert = &mut people[at];
            e.lines += lines;
            e.commits += commits;
            e.who.add(person);
            seen.add(at, &e.who);
        } else {
            let at = people.len();
            let mut who = Identity::named(&person.name);
            who.add(person);
            seen.add(at, &who);
            people.push(Expert {
                who,
                email: person.email.clone(),
                lines,
                commits,
                why: String::new(),
                role: None,
            });
        }
    };
    for (person, lines) in &blamed.lines {
        add(person, *lines, 0);
    }
    for person in &commits {
        add(person, 0, 1);
    }
    let total_lines = blamed.blamed;
    let total_commits = u32::try_from(commits.len()).unwrap_or(u32::MAX);
    // Each person's share of the lines plus their share of the commits, over one denominator.
    let score = |e: &Expert| {
        u64::from(e.lines) * u64::from(total_commits.max(1))
            + u64::from(e.commits) * u64::from(total_lines.max(1))
    };
    people.sort_by(|a, b| {
        score(b)
            .cmp(&score(a))
            .then_with(|| b.lines.cmp(&a.lines))
            .then_with(|| a.who.name.cmp(&b.who.name))
    });
    people.truncate(FILE_PEOPLE);
    for e in &mut people {
        e.why = expert_why(e, total_lines, total_commits, folder.as_deref());
        e.role = known.role(e.who.keys());
    }
    FileExperts {
        people,
        lines: total_lines,
        commits: total_commits,
        folder,
        cut: blamed.cut,
        slow: blamed.slow || log_slow,
    }
}

/// Why someone is listed for a file, in a few words: the lines first, they are the review's.
fn expert_why(e: &Expert, lines: u32, commits: u32, folder: Option<&str>) -> String {
    if e.lines > 0 {
        return if e.lines * 2 > lines {
            "wrote most of these lines".to_owned()
        } else {
            format!("wrote {} of these lines", e.lines)
        };
    }
    let place = |f: &str| {
        if f.is_empty() {
            "the repository".to_owned()
        } else {
            f.to_owned()
        }
    };
    match folder {
        Some(f) if e.commits * 2 > commits => format!("made most recent commits in {}", place(f)),
        Some(f) => format!(
            "made {} of the last {commits} commits in {}",
            e.commits,
            place(f)
        ),
        None if e.commits * 2 > commits => "made most of its recent commits".to_owned(),
        None => format!("made {} of its last {commits} commits", e.commits),
    }
}

/// Someone as git names them, after the repository's mailmap.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
struct Person {
    name: String,
    email: String,
}

/// Where each of a list's people is, by their name (trimmed, in any ASCII case) and their emails:
/// git's own lists of authors count one name as one person, whatever email each commit has. The
/// first listed of a name or an email is the one.
#[derive(Default)]
struct Seen<K> {
    names: HashMap<String, K>,
    emails: HashMap<String, K>,
}

impl<K: Copy + Ord> Seen<K> {
    /// The first listed that is `person`.
    fn find(&self, person: &Person) -> Option<K> {
        let by_name = name_key(&person.name).and_then(|n| self.names.get(&n));
        let by_email = self.emails.get(&person.email.to_lowercase());
        by_name.into_iter().chain(by_email).min().copied()
    }

    /// Lists `at` under its name and emails, where none listed before has them.
    fn add(&mut self, at: K, who: &Identity) {
        if let Some(name) = name_key(&who.name) {
            self.names.entry(name).or_insert(at);
        }
        for email in &who.emails {
            self.emails.entry(email.clone()).or_insert(at);
        }
    }
}

/// A name as [`Seen`] compares it: trimmed, in any ASCII case. None for no name.
fn name_key(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_ascii_lowercase())
}

/// What blame said of a file's lines.
#[derive(Debug, Default)]
struct Read {
    /// Each person, and how many of the lines they last changed.
    lines: Vec<(Person, u32)>,
    blamed: u32,
    cut: bool,
    slow: bool,
}

/// Who last changed the `touched` lines of `path` at `commit`: the ranges are kept to the file's
/// length there, and to [`MOST_LINES`] in all.
async fn blame_lines(root: &Path, commit: &str, path: &str, touched: &[(u32, u32)]) -> Read {
    let Some(bytes) = git::bytes_at_ref(root, commit, path).await else {
        return Read::default();
    };
    let length = line_count(&bytes);
    let (ranges, cut) = kept_ranges(touched, length);
    if ranges.is_empty() {
        return Read {
            cut,
            ..Read::default()
        };
    }
    let spans: Vec<String> = ranges.iter().map(|(a, b)| format!("-L{a},{b}")).collect();
    let mut args = vec!["blame", "--incremental", "-w"];
    args.extend(spans.iter().map(String::as_str));
    args.extend([commit, "--", path]);
    let said = git_said(root, &args, None).await;
    let lines = said.text.as_deref().map_or_default(blamed_people);
    Read {
        blamed: lines.iter().map(|(_, n)| n).sum(),
        lines,
        cut,
        slow: said.slow,
    }
}

/// How many lines a file has: its last line counts without a line end.
fn line_count(bytes: &[u8]) -> u32 {
    let ends = memchr::memchr_iter(b'\n', bytes).count();
    let last = usize::from(!bytes.is_empty() && !bytes.ends_with(b"\n"));
    u32::try_from(ends + last).unwrap_or(u32::MAX)
}

/// The ranges to blame: inside the file's `length` lines, joined where they meet, and no more
/// than [`MOST_LINES`] lines in all. Says whether any were left out.
fn kept_ranges(touched: &[(u32, u32)], length: u32) -> (Vec<(u32, u32)>, bool) {
    let mut sorted: Vec<(u32, u32)> = touched
        .iter()
        .map(|&(a, b)| (a.max(1), b.min(length)))
        .filter(|(a, b)| a <= b)
        .collect();
    sorted.sort_unstable();
    let mut joined: Vec<(u32, u32)> = Vec::new();
    for (a, b) in sorted {
        match joined.last_mut() {
            Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
            _ => joined.push((a, b)),
        }
    }
    let (mut kept, mut left, mut cut) = (Vec::new(), MOST_LINES, false);
    for (a, b) in joined {
        if left == 0 {
            cut = true;
            break;
        }
        let end = b.min(a + left - 1);
        cut |= end < b;
        left -= end - a + 1;
        kept.push((a, end));
    }
    (kept, cut)
}

/// `git blame --incremental`: a line "<sha> <old> <new> <count>" starts each run of lines, then
/// what is known of its commit the first time it comes up, and "filename" ends it.
fn blamed_people(said: &str) -> Vec<(Person, u32)> {
    let mut commits: HashMap<&str, Person> = HashMap::new();
    let mut counts: Vec<(&str, u32)> = Vec::new();
    let mut at: Option<(&str, u32)> = None;
    for line in said.lines() {
        let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
        if key.len() >= 40 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
            let count = rest.rsplit(' ').next().and_then(|n| n.parse().ok());
            at = count.map(|n| (key, n));
            continue;
        }
        let Some((sha, count)) = at else { continue };
        match key {
            "author" => rest.clone_into(&mut commits.entry(sha).or_default().name),
            "author-mail" => {
                let email = rest.trim_start_matches('<').trim_end_matches('>');
                email.clone_into(&mut commits.entry(sha).or_default().email);
            }
            "filename" => {
                counts.push((sha, count));
                at = None;
            }
            _ => {}
        }
    }
    let mut by_person: Vec<(Person, u32)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (sha, count) in counts {
        // Lines not committed at the base can't be: a base is a commit. Anyone nameless is skipped.
        let Some(person) = commits.get(sha).filter(|p| !p.email.is_empty()) else {
            continue;
        };
        match at.entry(person.email.to_lowercase()) {
            std::collections::hash_map::Entry::Occupied(i) => by_person[*i.get()].1 += count,
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(by_person.len());
                by_person.push((person.clone(), count));
            }
        }
    }
    by_person
}

/// The author of each commit of a `--format=%x1e%aN%x1f%aE` log, newest first.
fn commit_people(said: &str) -> Vec<Person> {
    changes_of(said).into_iter().map(|c| c.person).collect()
}

/// A reviewer to ask, and why: a person, or a team CODEOWNERS names.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "SuggestedReviewer")
)]
pub struct Suggestion {
    /// Their name as git has it, or the owner as CODEOWNERS writes it.
    pub name: String,
    pub handle: Option<String>,
    pub email: Option<String>,
    /// A CODEOWNERS team (`@org/team`), not a person.
    pub team: bool,
    /// Why, in a few words each.
    pub why: Vec<String>,
    /// The review's files they own or changed lately, the latest changed first, then those they
    /// only own; at most [`SUGGESTED_FILES`].
    pub files: Vec<SuggestedFile>,
}

/// One of the review's files, and what a suggested reviewer has to do with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct SuggestedFile {
    pub path: String,
    /// CODEOWNERS gives it to them.
    pub owned: bool,
    /// When they last changed it, in milliseconds, in the commits read.
    pub changed: Option<i64>,
}

/// The reviewers to suggest for a review.
#[derive(Debug, Default, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Suggestions {
    pub people: Vec<Suggestion>,
    /// Where the owners were read from; none without a CODEOWNERS file.
    pub codeowners: Option<String>,
    /// The review's files they were picked for.
    pub files: usize,
    /// The commits read for who changed them lately.
    pub commits: usize,
    /// git took too long to read the history: the owners alone decided.
    pub slow: bool,
}

/// Someone who could review, as [`rank`] weighs them.
#[derive(Debug, Default, Clone, PartialEq)]
struct Candidate {
    who: Identity,
    email: Option<String>,
    team: bool,
    /// The review's files CODEOWNERS gives them, and by which rules.
    owns: usize,
    rules: Vec<String>,
    /// The review's files they changed lately, and in how many commits.
    touched: usize,
    commits: usize,
    /// The review's files they own, and those they changed with when they last did.
    owned: Vec<String>,
    changed: HashMap<String, i64>,
}

/// Two or three reviewers for the review's `paths`, from who owns them (`owners`) and who changed
/// them in the history of `commit`, the base, read in one `git log`. The change's authors and you
/// are left out.
pub async fn suggest(
    root: &Path,
    commit: &str,
    paths: &[String],
    owners: Option<&Codeowners>,
    known: &Known,
) -> Suggestions {
    let mut candidates: HashMap<String, Candidate> = HashMap::new();
    if let Some(owners) = owners {
        for path in paths {
            let Some(owned) = owners.of(path) else {
                continue;
            };
            for owner in owned.owners {
                let c = candidates
                    .entry(owner.to_lowercase())
                    .or_insert_with(|| owner_candidate(owner));
                c.owns += 1;
                c.owned.push(path.clone());
                if !c.rules.iter().any(|r| r == owned.rule) {
                    c.rules.push(owned.rule.to_owned());
                }
            }
        }
    }
    let (history, slow) = recent_changes(root, commit, paths).await;
    let changed: HashSet<&str> = paths.iter().map(String::as_str).collect();
    // The candidates with emails, by name and email ([`Seen`]), each by its place in `keys`.
    let mut keys: Vec<String> = Vec::new();
    let mut place: HashMap<String, usize> = HashMap::new();
    let mut by = Seen::default();
    for (key, c) in candidates.iter().filter(|(_, c)| !c.who.emails.is_empty()) {
        by.add(keys.len(), &c.who);
        place.insert(key.clone(), keys.len());
        keys.push(key.clone());
    }
    let mut seen: HashMap<String, HashSet<&str>> = HashMap::new();
    for Change {
        person,
        at: when,
        files,
    } in &history
    {
        let hit: Vec<&str> = files
            .iter()
            .map(String::as_str)
            .filter(|f| changed.contains(f))
            .collect();
        if hit.is_empty() {
            continue;
        }
        // Known by their GitHub login, they are the owner of that name; else the person of the
        // same name or email already met.
        let key = login_of(&person.email)
            .filter(|h| candidates.contains_key(h))
            .or_else(|| by.find(person).map(|at| keys[at].clone()))
            .unwrap_or_else(|| person.email.to_lowercase());
        let c = candidates.entry(key.clone()).or_default();
        let at = place.get(&key).copied().unwrap_or(keys.len());
        // The first commit names them: an owner's `@login` becomes the person's name.
        if c.commits == 0 {
            if let Some(old) = name_key(&c.who.name).filter(|old| by.names.get(old) == Some(&at)) {
                by.names.remove(&old);
            }
            c.who.name.clone_from(&person.name);
            c.email.get_or_insert_with(|| person.email.clone());
        }
        c.who.add(person);
        if at == keys.len() {
            place.insert(key.clone(), at);
            keys.push(key.clone());
        }
        by.add(at, &c.who);
        c.commits += 1;
        // The log is newest first: a file's first commit here is when they last changed it.
        for file in &hit {
            c.changed.entry((*file).to_owned()).or_insert(*when);
        }
        seen.entry(key).or_default().extend(hit);
    }
    for (key, files) in seen {
        if let Some(c) = candidates.get_mut(&key) {
            c.touched = files.len();
        }
    }
    let left: Vec<Candidate> = candidates
        .into_values()
        .filter(|c| known.role(c.who.keys().chain(c.email.as_deref())).is_none())
        .collect();
    Suggestions {
        people: rank(left, paths.len()),
        codeowners: owners.map(|o| o.file.clone()),
        files: paths.len(),
        commits: history.len(),
        slow,
    }
}

fn owner_candidate(owner: &str) -> Candidate {
    let team = owner.starts_with('@') && owner.contains('/');
    let (handle, email) = if owner.starts_with('@') {
        (Some(owner.to_owned()), None)
    } else {
        (login_of(owner), Some(owner.to_owned()))
    };
    Candidate {
        who: Identity {
            name: owner.to_owned(),
            handle,
            emails: email.iter().map(|e| e.to_lowercase()).collect(),
        },
        email,
        team,
        ..Candidate::default()
    }
}

/// The best [`SUGGESTED`] of `candidates` for a review of `files` files: each scores the share of
/// the files they own plus the share they changed lately; a tie goes to the owner, then to who
/// made more of the recent commits. Where owners alone would fill every place, the last goes to
/// who changed the most of these files lately: a catch-all team owns more than anyone writes.
fn rank(mut candidates: Vec<Candidate>, files: usize) -> Vec<Suggestion> {
    // Both shares are of the same files: their sum is in proportion to the sum of the counts.
    let score = |c: &Candidate| c.owns + c.touched;
    candidates.retain(|c| c.owns + c.touched > 0);
    candidates.sort_by(|a, b| {
        score(b)
            .cmp(&score(a))
            .then_with(|| b.owns.cmp(&a.owns))
            .then_with(|| b.commits.cmp(&a.commits))
            .then_with(|| a.who.name.cmp(&b.who.name))
    });
    let wrote = candidates.iter().position(|c| c.touched > 0);
    if let Some(at) = wrote.filter(|&at| at >= SUGGESTED) {
        let writer = candidates.remove(at);
        candidates.insert(SUGGESTED - 1, writer);
    }
    candidates
        .into_iter()
        .take(SUGGESTED)
        .map(|c| {
            let mut why = Vec::new();
            if c.owns > 0 {
                why.push(match c.rules.as_slice() {
                    [rule] => format!("owns {rule}"),
                    _ if c.owns == files => "owns all these files".to_owned(),
                    _ => format!("owns {} of these files", c.owns),
                });
            }
            if c.touched > 0 {
                why.push(if files == 1 {
                    "changed this file lately".to_owned()
                } else if c.touched == files {
                    "changed all these files lately".to_owned()
                } else {
                    format!("changed {} of these files lately", c.touched)
                });
            }
            let files = suggested_files(&c);
            Suggestion {
                name: c.who.name,
                handle: c.who.handle,
                email: c.email,
                team: c.team,
                why,
                files,
            }
        })
        .collect()
}

/// A suggestion's files: those they changed, the latest first, then those they only own, by path.
fn suggested_files(c: &Candidate) -> Vec<SuggestedFile> {
    let mut changed: Vec<(&String, &i64)> = c.changed.iter().collect();
    changed.sort_unstable_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let mut only_owned: Vec<&String> = c
        .owned
        .iter()
        .filter(|p| !c.changed.contains_key(*p))
        .collect();
    only_owned.sort_unstable();
    only_owned.dedup();
    changed
        .into_iter()
        .map(|(path, at)| SuggestedFile {
            path: path.clone(),
            owned: c.owned.contains(path),
            changed: Some(*at),
        })
        .chain(only_owned.into_iter().map(|path| SuggestedFile {
            path: path.clone(),
            owned: true,
            changed: None,
        }))
        .take(SUGGESTED_FILES)
        .collect()
}

/// The authors of the newest [`REVIEW_COMMITS`] commits at `commit` that changed any of `paths`,
/// each with the ones of them it changed; and whether git took too long. The paths go to git on
/// its input, as a review can change more than a command line holds.
async fn recent_changes(root: &Path, commit: &str, paths: &[String]) -> (Vec<Change>, bool) {
    // A name with a line end in it can't be given one a line.
    let listed: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|p| !p.contains('\n'))
        .collect();
    if listed.is_empty() {
        return (Vec::new(), false);
    }
    let specs = pathspecs(&listed);
    let max = format!("--max-count={REVIEW_COMMITS}");
    let args = [
        "log",
        "--no-merges",
        "--format=%x1e%aN%x1f%aE%x1f%at",
        "--name-only",
        "-z",
        &max,
        commit,
        "--stdin",
    ];
    let input = if specs.is_empty() {
        String::new()
    } else {
        format!("--\n{}\n", specs.join("\n"))
    };
    let said = git_said(root, &args, Some(input)).await;
    let commits = said.text.as_deref().map_or_default(changes_of);
    (commits, said.slow)
}

/// What the log of a review's files is asked about: the files, or for a review of more than
/// [`MOST_PATHSPECS`], the fewest folders that hold them, as deep as can be. git compares each
/// commit with every one it is given: 11,000 files took it past [`GIT_LIMIT`] for 300 commits,
/// where their 100 folders take a second. What a folder's commits changed of other files is left
/// out afterwards. None, for the whole repository, where even its top folders are too many.
fn pathspecs(paths: &[&str]) -> Vec<String> {
    if paths.len() <= MOST_PATHSPECS {
        return paths.iter().map(|p| (*p).to_owned()).collect();
    }
    let deepest = paths
        .iter()
        .map(|p| p.matches('/').count())
        .max()
        .unwrap_or(0);
    for depth in (1..=deepest).rev() {
        let folders: std::collections::BTreeSet<String> = paths
            .iter()
            .map(|p| {
                let parts: Vec<&str> = p.split('/').collect();
                parts[..parts.len().min(depth)].join("/")
            })
            .collect();
        if folders.len() <= MOST_PATHSPECS {
            return folders.into_iter().collect();
        }
    }
    Vec::new()
}

/// One commit of a log: its author, when they made it (in ms; 0 when the log didn't say) and
/// the files it changed of those the log was asked about.
struct Change {
    person: Person,
    at: i64,
    files: Vec<String>,
}

/// The commits of a `--format=%x1e%aN%x1f%aE[%x1f%at]` log, with `--name-only -z` their files.
fn changes_of(said: &str) -> Vec<Change> {
    said.split('\u{1e}')
        .filter_map(|c| {
            let (name, rest) = c.split_once('\u{1f}')?;
            let mut fields = rest.split('\0');
            let head = fields.next()?;
            let (email, at) = match head.split_once('\u{1f}') {
                Some((email, at)) => (email, at.trim().parse::<i64>().unwrap_or(0) * 1000),
                None => (head, 0),
            };
            let email = email.trim().to_owned();
            let files = fields
                .map(|f| f.trim_start_matches('\n'))
                .filter(|f| !f.is_empty())
                .map(str::to_owned)
                .collect();
            let person = Person {
                name: name.to_owned(),
                email,
            };
            (!person.email.is_empty()).then_some(Change { person, at, files })
        })
        .collect()
}

/// What a git read printed, or that it took too long ([`GIT_LIMIT`]).
struct Said {
    text: Option<String>,
    slow: bool,
}

/// git in `root` with `args`, and `input` on its input; stopped after [`GIT_LIMIT`].
async fn git_said(root: &Path, args: &[&str], input: Option<String>) -> Said {
    let mut cmd = git::command(root);
    cmd.args(args)
        .env(git::LITERAL_PATHS.0, git::LITERAL_PATHS.1);
    let input = input.unwrap_or_default();
    match tokio::time::timeout(GIT_LIMIT, git::fed(cmd, input.as_bytes())).await {
        Err(_) => Said {
            text: None,
            slow: true,
        },
        Ok(out) => Said {
            text: out.map(|o| String::from_utf8_lossy(&o).into_owned()),
            slow: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{git, repo};

    fn owners_of(rules: &str, path: &str) -> Option<Vec<String>> {
        Codeowners::parse("CODEOWNERS", rules)
            .of(path)
            .map(|o| o.owners.to_vec())
    }

    fn owner(rules: &str, path: &str) -> Option<String> {
        owners_of(rules, path).and_then(|o| o.into_iter().next())
    }

    #[test]
    fn the_last_rule_that_matches_decides() {
        let rules = "* @all\n*.rs @rust\ncrates/ @crates\n";
        assert_eq!(owner(rules, "crates/a/b.rs").as_deref(), Some("@crates"));
        assert_eq!(owner(rules, "src/b.rs").as_deref(), Some("@rust"));
        assert_eq!(owner(rules, "README.md").as_deref(), Some("@all"));
        // A later rule that names nobody leaves the path unowned.
        assert_eq!(owners_of("* @all\ndocs/ \n", "docs/a.md"), Some(vec![]));
    }

    #[test]
    fn a_slash_at_the_start_or_in_the_middle_anchors_a_pattern_to_the_root() {
        let rules = "/build/ @root-build\n";
        assert_eq!(
            owner(rules, "build/out.txt").as_deref(),
            Some("@root-build")
        );
        assert_eq!(owner(rules, "app/build/out.txt"), None);
        let rules = "docs/guide @guide\n";
        assert_eq!(owner(rules, "docs/guide/a.md").as_deref(), Some("@guide"));
        assert_eq!(owner(rules, "app/docs/guide/a.md"), None);
        // With no slash but at its end it matches at any depth.
        let rules = "apps/ @apps\nMakefile @make\n";
        assert_eq!(owner(rules, "web/apps/a.ts").as_deref(), Some("@apps"));
        assert_eq!(owner(rules, "apps/a.ts").as_deref(), Some("@apps"));
        assert_eq!(owner(rules, "deep/in/Makefile").as_deref(), Some("@make"));
    }

    #[test]
    fn a_folder_pattern_owns_everything_in_it_and_never_a_file_of_that_name() {
        let rules = "/crates/nit-repo @repo\nlogs/ @logs\n";
        assert_eq!(
            owner(rules, "crates/nit-repo/src/git.rs").as_deref(),
            Some("@repo")
        );
        assert_eq!(owner(rules, "crates/nit-repo").as_deref(), Some("@repo"));
        assert_eq!(owner(rules, "a/logs/today.txt").as_deref(), Some("@logs"));
        assert_eq!(owner(rules, "a/logs"), None);
    }

    #[test]
    fn one_star_stays_in_its_folder_and_two_cross_folders() {
        let rules = "docs/* @docs\n";
        assert_eq!(owner(rules, "docs/start.md").as_deref(), Some("@docs"));
        assert_eq!(owner(rules, "docs/build/trouble.md"), None);
        let rules = "*.js @js\n";
        assert_eq!(owner(rules, "a/b/c.js").as_deref(), Some("@js"));
        assert_eq!(owner(rules, "a/b/c.jsx"), None);
        let rules = "/web/**/ui/*.tsx @ui\n";
        assert_eq!(owner(rules, "web/ui/Button.tsx").as_deref(), Some("@ui"));
        assert_eq!(
            owner(rules, "web/modules/people/ui/People.tsx").as_deref(),
            Some("@ui")
        );
        assert_eq!(owner(rules, "web/modules/people/People.tsx"), None);
        let rules = "**/logs @logs\ndocs/** @docs\n";
        assert_eq!(owner(rules, "x/y/logs/a.txt").as_deref(), Some("@logs"));
        assert_eq!(owner(rules, "docs/a/b/c.md").as_deref(), Some("@docs"));
        assert_eq!(owner("v?.txt @v\n", "v1.txt").as_deref(), Some("@v"));
    }

    #[test]
    fn owners_are_users_teams_and_emails_and_the_rest_of_a_line_can_be_a_comment() {
        let rules = "# who owns what\n\n*.rs @ada @acme/core dev@acme.io # the engine\nmy\\ file.md @ada\n!skip @x\n[Section]\n";
        assert_eq!(
            owners_of(rules, "a.rs"),
            Some(vec![
                "@ada".into(),
                "@acme/core".into(),
                "dev@acme.io".into()
            ])
        );
        assert_eq!(owner(rules, "my file.md").as_deref(), Some("@ada"));
        assert_eq!(owner(rules, "skip"), None);
        assert_eq!(Codeowners::parse("CODEOWNERS", rules).rules.len(), 2);
    }

    #[tokio::test]
    async fn codeowners_is_read_from_the_first_place_github_looks() {
        let dir = repo();
        let d = dir.path();
        std::fs::create_dir_all(d.join(".github")).unwrap();
        std::fs::create_dir_all(d.join("docs")).unwrap();
        std::fs::write(d.join("docs/CODEOWNERS"), "* @docs\n").unwrap();
        std::fs::write(d.join("CODEOWNERS"), "* @root\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "owners"]);
        let read = codeowners(d, "HEAD").await.unwrap();
        assert_eq!(read.file, "CODEOWNERS");
        std::fs::write(d.join(".github/CODEOWNERS"), "* @github\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "github owners"]);
        let read = codeowners(d, "HEAD").await.unwrap();
        assert_eq!(
            (read.file.as_str(), read.of("a").unwrap().owners),
            (".github/CODEOWNERS", &["@github".to_owned()][..])
        );
        assert!(codeowners(d, "HEAD~2").await.is_none());
    }

    /// Commits `text` as `path`, by `who` (`name <email>`).
    fn commit_as(d: &Path, who: (&str, &str), path: &str, text: &str) {
        if let Some((folder, _)) = path.rsplit_once('/') {
            std::fs::create_dir_all(d.join(folder)).unwrap();
        }
        std::fs::write(d.join(path), text).unwrap();
        git(d, &["add", "."]);
        let author = format!("{} <{}>", who.0, who.1);
        // One fixed clock for every commit: "latest first" then never depends on whether two commits
        // happened to land in the same wall-clock second. Equal times make the files tie and sort by
        // path, so the ordering is the same on a slow machine and a fast one.
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
            ])
            .env("GIT_AUTHOR_DATE", FIXED_COMMIT_TIME)
            .env("GIT_COMMITTER_DATE", FIXED_COMMIT_TIME)
            .args(["commit", "-q", "--author", &author, "-m", path])
            .current_dir(d)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Recent enough that the test's "in milliseconds" floor still holds, and the same for every
    /// commit `commit_as` writes.
    const FIXED_COMMIT_TIME: &str = "2025-01-01T00:00:00 +0000";

    const ADA: (&str, &str) = ("Ada", "ada@acme.io");
    const BOB: (&str, &str) = ("Bob", "1234+bob@users.noreply.github.com");
    const CY: (&str, &str) = ("Cy", "cy@acme.io");

    #[tokio::test]
    async fn a_files_people_are_who_wrote_its_touched_lines_then_who_keeps_it() {
        let dir = repo();
        let d = dir.path();
        let ten = (1..=10)
            .map(|i| format!("line {i}\n"))
            .collect::<Vec<_>>()
            .concat();
        commit_as(d, ADA, "src/a.rs", &ten);
        let bob = ten
            .replace("line 8\n", "bob 8\n")
            .replace("line 9\n", "bob 9\n");
        commit_as(d, BOB, "src/a.rs", &bob);
        commit_as(d, CY, "src/b.rs", "other\n");
        let base = git(d, &["rev-parse", "HEAD"]).trim().to_owned();
        // The review changes lines 1 to 3 and 8: Ada wrote three of them, Bob one.
        let experts = file_experts(
            d,
            &base,
            Some("src/a.rs"),
            "src/a.rs",
            &[(1, 3), (8, 8)],
            &Known::default(),
        )
        .await;
        let who: Vec<(&str, u32, u32, &str)> = experts
            .people
            .iter()
            .map(|e| (e.who.name.as_str(), e.lines, e.commits, e.why.as_str()))
            .collect();
        assert_eq!(
            who,
            [
                ("Ada", 3, 1, "wrote most of these lines"),
                ("Bob", 1, 1, "wrote 1 of these lines")
            ]
        );
        assert_eq!(experts.people[1].who.handle.as_deref(), Some("@bob"));
        assert_eq!((experts.lines, experts.commits, experts.cut), (4, 2, false));
        // Past the file's end, the ranges stop at its last line.
        let past = file_experts(
            d,
            &base,
            Some("src/a.rs"),
            "src/a.rs",
            &[(10, 11)],
            &Known::default(),
        )
        .await;
        assert_eq!(past.lines, 1);
        // A new file has no lines at the base: the people of its folder count.
        let new = file_experts(d, &base, None, "src/c.rs", &[], &Known::default()).await;
        assert_eq!(new.folder.as_deref(), Some("src/"));
        assert_eq!(new.people[0].why, "made 1 of the last 3 commits in src/");
    }

    #[test]
    fn touched_ranges_are_kept_to_the_file_joined_and_capped() {
        assert_eq!(
            kept_ranges(&[(5, 9), (1, 2), (3, 4), (20, 30)], 25),
            (vec![(1, 9), (20, 25)], false)
        );
        assert_eq!(kept_ranges(&[(0, 0)], 10), (vec![], false));
        let (kept, cut) = kept_ranges(&[(1, 1500), (2001, 3000)], 5000);
        assert_eq!((kept, cut), (vec![(1, 1500), (2001, 2500)], true));
    }

    #[tokio::test]
    async fn suggestions_join_a_login_to_its_owner_and_leave_out_the_change_and_you() {
        let dir = repo();
        let d = dir.path();
        commit_as(
            d,
            ADA,
            "CODEOWNERS",
            "/api/ @bob\n/web/ @acme/web\n/lib/ @dana\n",
        );
        commit_as(d, BOB, "api/a.rs", "a\n");
        commit_as(d, BOB, "api/b.rs", "b\n");
        commit_as(d, CY, "web/c.ts", "c\n");
        commit_as(d, CY, "lib/d.rs", "d\n");
        let base = git(d, &["rev-parse", "HEAD"]).trim().to_owned();
        let paths: Vec<String> = ["api/a.rs", "api/b.rs", "web/c.ts", "lib/d.rs"]
            .map(str::to_owned)
            .into();
        let owners = codeowners(d, &base).await;
        let found = suggest(d, &base, &paths, owners.as_ref(), &Known::default()).await;
        let named: Vec<(&str, Vec<&str>)> = found
            .people
            .iter()
            .map(|s| (s.name.as_str(), s.why.iter().map(String::as_str).collect()))
            .collect();
        // Bob's commits say he is @bob, who owns /api/. Ada wrote only the CODEOWNERS file.
        assert_eq!(
            named,
            [
                ("Bob", vec!["owns /api/", "changed 2 of these files lately"]),
                ("Cy", vec!["changed 2 of these files lately"]),
                ("@acme/web", vec!["owns /web/"]),
            ]
        );
        assert_eq!(found.people[0].handle.as_deref(), Some("@bob"));
        assert!(found.people[2].team);
        // Each with the files behind it: owned, changed and when, the latest first.
        let files = |at: usize| {
            found.people[at]
                .files
                .iter()
                .map(|f| (f.path.as_str(), f.owned, f.changed.is_some()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            files(0),
            [("api/a.rs", true, true), ("api/b.rs", true, true)]
        );
        assert_eq!(
            files(1),
            [("lib/d.rs", false, true), ("web/c.ts", false, true)]
        );
        assert_eq!(files(2), [("web/c.ts", true, false)]);
        let when = found.people[0].files[0].changed.unwrap();
        assert!(when > 1_600_000_000_000, "in milliseconds: {when}");
        assert_eq!(
            (found.codeowners.as_deref(), found.files, found.commits),
            (Some("CODEOWNERS"), 4, 4)
        );
        // The change's author and you, by email or by login, are left out.
        let mut known = Known::default();
        known.authors.insert("cy@acme.io".to_owned());
        known.add_login("BOB", Role::You);
        let found = suggest(d, &base, &paths, owners.as_ref(), &known).await;
        let left: Vec<&str> = found.people.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(left, ["@acme/web", "@dana"]);
    }

    #[test]
    fn the_most_files_owned_and_changed_come_first_and_a_tie_goes_to_the_owner() {
        let candidate = |name: &str, owns, touched, commits| Candidate {
            who: Identity::named(name),
            owns,
            touched,
            commits,
            rules: vec!["/x/".to_owned(), "/y/".to_owned()],
            ..Candidate::default()
        };
        let ranked = rank(
            vec![
                candidate("toucher", 0, 2, 9),
                candidate("owner", 2, 0, 0),
                candidate("both", 4, 4, 1),
                candidate("nobody", 0, 0, 5),
            ],
            4,
        );
        let named: Vec<(&str, Vec<&str>)> = ranked
            .iter()
            .map(|s| (s.name.as_str(), s.why.iter().map(String::as_str).collect()))
            .collect();
        assert_eq!(
            named,
            [
                (
                    "both",
                    vec!["owns all these files", "changed all these files lately"]
                ),
                ("owner", vec!["owns 2 of these files"]),
                ("toucher", vec!["changed 2 of these files lately"]),
            ]
        );
        // Owners that would fill every place leave the last to who changed the files.
        let ranked = rank(
            vec![
                candidate("@all", 4, 0, 0),
                candidate("@web", 3, 0, 0),
                candidate("@api", 2, 0, 0),
                candidate("writer", 0, 1, 1),
            ],
            4,
        );
        let filled: Vec<&str> = ranked.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(filled, ["@all", "@web", "writer"]);
        assert_eq!(
            login_of("1234+Bob@users.noreply.github.com").as_deref(),
            Some("@bob")
        );
        assert_eq!(
            login_of("bob@users.noreply.github.com").as_deref(),
            Some("@bob")
        );
        assert_eq!(login_of("bob@acme.io"), None);
    }

    #[test]
    fn a_big_review_asks_the_log_about_the_fewest_deepest_folders_that_hold_its_files() {
        let few = ["a/b/c.rs", "README.md"];
        assert_eq!(pathspecs(&few), few.map(str::to_owned));
        let many: Vec<String> = (0..150)
            .map(|i| format!("apps/{}/src/f{i}.ts", i % 3))
            .chain(["README.md".to_owned()])
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            pathspecs(&many),
            ["README.md", "apps/0/src", "apps/1/src", "apps/2/src"]
        );
        let wide: Vec<String> = (0..150).map(|i| format!("top{i}.md")).collect();
        let wide: Vec<&str> = wide.iter().map(String::as_str).collect();
        assert_eq!(pathspecs(&wide), Vec::<String>::new());
    }

    fn identity(name: &str, email: &str) -> Identity {
        Identity {
            name: name.to_owned(),
            handle: None,
            emails: vec![email.to_owned()],
        }
    }

    #[test]
    fn one_name_is_one_person_whatever_email_each_commit_has() {
        let bea = |email: &str| Person {
            name: "Bea".to_owned(),
            email: email.to_owned(),
        };
        let listed = |name: &str, email: &str| {
            let mut seen = Seen::default();
            seen.add(0, &identity(name, email));
            seen
        };
        assert_eq!(
            listed("bea", "bea@work.io").find(&bea("bea@home.io")),
            Some(0)
        );
        assert_eq!(
            listed("Someone", "bea@work.io").find(&bea("Bea@Work.io")),
            Some(0)
        );
        assert_eq!(listed("Bo", "bo@work.io").find(&bea("bea@home.io")), None);
    }

    #[test]
    fn blame_runs_are_counted_by_who_made_them() {
        let said = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 1 1 2\nauthor Ada\nauthor-mail <ada@acme.io>\nsummary x\nfilename a.rs\nbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb 3 3 1\nauthor Bob\nauthor-mail <bob@acme.io>\nfilename a.rs\naaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 9 9 4\nfilename a.rs\n";
        let people: Vec<(String, u32)> = blamed_people(said)
            .into_iter()
            .map(|(p, n)| (p.name, n))
            .collect();
        assert_eq!(people, [("Ada".to_owned(), 6), ("Bob".to_owned(), 1)]);
    }

    #[test]
    fn a_long_name_against_many_stars_is_decided_without_backtracking_far() {
        let name = "a".repeat(20_000);
        let stars: Vec<char> = "*a*a*a*a*a*a*b".chars().collect();
        assert!(!glob_part(&stars, &name));
        let ends: Vec<char> = "*a*a*a*a*a*a".chars().collect();
        assert!(glob_part(&ends, &name));
        let wide: Vec<char> = "é?*\\*x".chars().collect();
        assert!(glob_part(&wide, "éü-long-*x"));
        assert!(!glob_part(&wide, "éü-long-x"));
    }

    #[test]
    fn many_rules_decide_many_paths_by_the_last_that_matches() {
        let rules: String = (0..2_000)
            .map(|i| format!("/src/m{i}/ @team{i}\n"))
            .chain(["*.lock @locks\n".to_owned()])
            .collect();
        let owners = Codeowners::parse("CODEOWNERS", &rules);
        for i in (0..20_000).step_by(37) {
            let path = format!("src/m{}/deep/f{i}.rs", i % 2_000);
            let owned = owners.of(&path).unwrap();
            assert_eq!(owned.owners, [format!("@team{}", i % 2_000)]);
        }
        assert_eq!(owners.of("src/m3/Cargo.lock").unwrap().rule, "*.lock");
        assert_eq!(owners.of("lib/x.rs"), None);
    }

    #[test]
    fn blame_of_many_authors_counts_each_once() {
        let mut said = String::new();
        for i in 0..20_000 {
            let sha = format!("{i:040x}");
            let _ = std::fmt::Write::write_fmt(
                &mut said,
                format_args!(
                    "{sha} {i} {i} 2\nauthor P{}\nauthor-mail <P{}@x.org>\nfilename f\n",
                    i % 5_000,
                    i % 5_000
                ),
            );
            // The same commit again: what is known of it isn't repeated.
            let _ =
                std::fmt::Write::write_fmt(&mut said, format_args!("{sha} 0 0 1\nfilename f\n"));
        }
        let people = blamed_people(&said);
        assert_eq!(people.len(), 5_000);
        assert!(people.iter().all(|(_, n)| *n == 12));
        assert_eq!(people[7].0.email, "P7@x.org");
    }

    #[test]
    fn the_first_listed_of_a_name_or_an_email_is_found() {
        let mut seen = Seen::default();
        for i in 0..50_000usize {
            seen.add(
                i,
                &identity(&format!(" Person {i} "), &format!("p{i}@x.org")),
            );
        }
        seen.add(50_000, &identity("person 3", "late@x.org"));
        let ask = |name: &str, email: &str| {
            seen.find(&Person {
                name: name.to_owned(),
                email: email.to_owned(),
            })
        };
        assert_eq!(ask("PERSON 3", "nobody@x.org"), Some(3));
        assert_eq!(ask("someone", "P40000@X.org"), Some(40_000));
        assert_eq!(ask("person 9", "p2@x.org"), Some(2));
        assert_eq!(ask("", "late@x.org"), Some(50_000));
        assert_eq!(ask("  ", "none@x.org"), None);
    }
}
