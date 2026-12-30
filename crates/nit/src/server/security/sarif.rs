//! Running a scanner and reading what it prints: SARIF is the one format nit reads, from every
//! scanner, nit's own and your plugins' alike.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Stdio;

use serde_json::Value;
use tokio::io::AsyncReadExt;

use nit_app::types::{SecurityFinding, SecurityLevel};

/// What a scan's findings are kept to.
pub(crate) struct Scope<'a> {
    /// The scanner's id, which each finding names.
    pub scanner: &'a str,
    /// What the page calls it, for its errors.
    pub name: &'a str,
    /// The checkout: an absolute path under it is read as the path from it.
    pub root: &'a Path,
    pub changed: &'a BTreeSet<String>,
    /// Findings in any file, not only the changed ones.
    pub everything: bool,
    /// Findings below it are left out.
    pub lowest: SecurityLevel,
}

/// SARIF as findings, worst first: those in changed files (any file with `everything`), and how
/// many more are in other files. Findings below `lowest`, and results with no file, are left out.
/// Nothing printed is nothing found.
pub(crate) fn read(text: &str, at: &Scope<'_>) -> Result<(Vec<SecurityFinding>, usize), String> {
    if text.trim().is_empty() {
        return Ok((vec![], 0));
    }
    let doc: Value =
        serde_json::from_str(text).map_err(|e| format!("{}'s answer isn't SARIF: {e}", at.name))?;
    match doc.get("version").and_then(Value::as_str) {
        Some("2.1.0") => {}
        Some(other) => {
            return Err(format!(
                "{}'s answer is SARIF {other}; nit reads SARIF 2.1.0",
                at.name
            ))
        }
        None => {
            return Err(format!(
                "{}'s answer is missing SARIF's version; nit reads SARIF 2.1.0",
                at.name
            ))
        }
    }
    let none = vec![];
    let mut found = vec![];
    let mut outside = 0;
    for run in doc["runs"].as_array().unwrap_or(&none) {
        let rules = run["tool"]["driver"]["rules"].as_array().unwrap_or(&none);
        for res in run["results"].as_array().unwrap_or(&none) {
            let index = res["ruleIndex"]
                .as_u64()
                .or_else(|| res["rule"]["index"].as_u64());
            let rule = index
                .and_then(|i| rules.get(usize::try_from(i).ok()?))
                .or_else(|| {
                    let id = res["ruleId"].as_str()?;
                    rules.iter().find(|r| r["id"] == id)
                });
            let id = res["ruleId"]
                .as_str()
                .or_else(|| res["rule"]["id"].as_str())
                .or_else(|| rule.and_then(|r| r["id"].as_str()))
                .unwrap_or_default();
            let Some(severity) = level(res, rule) else {
                continue;
            };
            if severity > at.lowest {
                continue;
            }
            let place = &res["locations"][0]["physicalLocation"];
            let Some(path) = place["artifactLocation"]["uri"]
                .as_str()
                .and_then(|uri| relative(uri, at.root))
            else {
                continue;
            };
            if !at.everything && !at.changed.contains(&path) {
                outside += 1;
                continue;
            }
            let line = place["region"]["startLine"]
                .as_u64()
                .and_then(|l| u32::try_from(l).ok())
                .unwrap_or(1)
                .max(1);
            let end = place["region"]["endLine"]
                .as_u64()
                .and_then(|l| u32::try_from(l).ok())
                .unwrap_or(line)
                .max(line);
            let title = rule
                .and_then(|r| r["shortDescription"]["text"].as_str())
                .or_else(|| res["message"]["text"].as_str())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(id);
            let title = title.lines().next().unwrap_or(id).trim();
            found.push(SecurityFinding {
                scanner: at.scanner.to_owned(),
                path,
                line,
                end,
                severity,
                rule: (if id.is_empty() { title } else { id }).to_owned(),
                title: title.to_owned(),
                url: rule
                    .and_then(|r| r["helpUri"].as_str())
                    .filter(|u| u.starts_with("https://"))
                    .map(str::to_owned),
            });
        }
    }
    sort(&mut found);
    Ok((found, outside))
}

/// Worst first, then by place; each once.
pub(crate) fn sort(found: &mut Vec<SecurityFinding>) {
    found.sort_by(|a, b| {
        (a.severity, &a.path, a.line, &a.rule, &a.scanner)
            .cmp(&(b.severity, &b.path, b.line, &b.rule, &b.scanner))
    });
    found.dedup();
}

/// A result's severity: the level a rule is tagged with (Trivy's), else its security severity
/// score (CVSS, as GitHub reads SARIF), else the result's level, which says less.
fn level(res: &Value, rule: Option<&Value>) -> Option<SecurityLevel> {
    let props = rule.map(|r| &r["properties"]);
    let tags = props.and_then(|p| p["tags"].as_array());
    let tagged = tags.and_then(|tags| {
        SecurityLevel::ALL
            .into_iter()
            .find(|l| tags.iter().any(|t| t.as_str() == Some(l.name())))
    });
    let scored = || {
        let score = props.map(|p| &p["security-severity"])?;
        let score = score
            .as_f64()
            .or_else(|| score.as_str()?.trim().parse().ok())?;
        Some(match score {
            s if s >= 9.0 => SecurityLevel::Critical,
            s if s >= 7.0 => SecurityLevel::High,
            s if s >= 4.0 => SecurityLevel::Medium,
            _ => SecurityLevel::Low,
        })
    };
    tagged.or_else(scored).or_else(|| {
        let said = res["level"]
            .as_str()
            .or_else(|| rule.and_then(|r| r["defaultConfiguration"]["level"].as_str()));
        match said {
            Some("error") => Some(SecurityLevel::High),
            Some("note") => Some(SecurityLevel::Low),
            Some("none") => None,
            // SARIF's default level.
            _ => Some(SecurityLevel::Medium),
        }
    })
}

/// A result's file as the path from the checkout: `file://` and `./` taken off, `%20` read, an
/// absolute path under `root` made relative. `None` for no file, or one outside the checkout.
fn relative(uri: &str, root: &Path) -> Option<String> {
    let uri = uri.strip_prefix("file://").unwrap_or(uri);
    let path = decoded(uri);
    let path = if path.starts_with('/') {
        let root = root.to_string_lossy();
        let root = root.trim_end_matches('/');
        path.strip_prefix(root)?.strip_prefix('/')?.to_owned()
    } else {
        path
    };
    let path = path.trim_start_matches("./");
    (!path.is_empty()).then(|| path.to_owned())
}

/// `%xx` escapes read as their bytes.
fn decoded(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).copied(),
            bytes.get(i + 2).copied(),
        ) {
            (b'%', Some(a), Some(b)) if hex(a).is_some() && hex(b).is_some() => {
                let (a, b) = (hex(a).unwrap_or(0), hex(b).unwrap_or(0));
                out.push(u8::try_from(a * 16 + b).unwrap_or(b'?'));
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Stops the process group it is given when dropped: a scan stopped for a newer patch, or for a
/// closed review, takes the scanner's own children with it.
struct Group(Option<u32>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self
            .0
            .and_then(|p| rustix::process::Pid::from_raw(p.cast_signed()))
        {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

/// How many of a failed scanner's last lines of stderr say why it failed, when it didn't crash.
const LAST_WORDS: usize = 3;

/// Runs `command` in `root`, in a process group of its own, and gives what it printed. A scanner
/// that prints nothing failed, in its last words, unless it ended with one of `nothing_to_scan`.
pub(crate) async fn run(
    root: &Path,
    name: &str,
    command: &[String],
    nothing_to_scan: &[i32],
) -> Result<String, String> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| format!("{name} has no command"))?;
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{name} couldn't start: {e}"))?;
    let mut group = Group(child.id());
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(format!("{name} couldn't start: no output"));
    };
    let (mut out, mut err) = (String::new(), String::new());
    let _ = tokio::join!(
        stdout.read_to_string(&mut out),
        stderr.read_to_string(&mut err)
    );
    let status = child.wait().await.map_err(|e| e.to_string())?;
    // Ended by itself: nothing of its group is left to stop.
    group.0 = None;
    if out.trim().is_empty() {
        if status.code().is_some_and(|c| nothing_to_scan.contains(&c)) {
            return Ok(String::new());
        }
        // A Go program that crashed (every scanner is one) says why on its first `panic:` or
        // `fatal error:` line, with its stack after it: that line. Else its last few lines, not
        // one: some say the cause first and then how to find out more (mise's shims), some log
        // first and say the cause last (Trivy's FATAL).
        let lines: Vec<&str> = err
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.is_empty())
            .collect();
        let crash = lines
            .iter()
            .find(|l| l.starts_with("panic: ") || l.starts_with("fatal error: "));
        let said = match (crash, lines.len()) {
            (Some(line), _) => (*line).to_owned(),
            (None, 0) => "it printed nothing".to_owned(),
            (None, n) => lines[n.saturating_sub(LAST_WORDS)..].join("\n"),
        };
        return Err(match status.code() {
            Some(code) => format!("{name} stopped with code {code}: {said}"),
            None => format!("{name} was stopped: {said}"),
        });
    }
    Ok(out)
}
