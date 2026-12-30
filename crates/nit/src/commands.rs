//! The commands nit runs for you in a terminal, one file each. Each stands on `link` (how a
//! process reaches the daemon) and `this_nit`, never on another command. What they print with is
//! here: rows of a report, sizes and times as people say them.

pub mod license;
pub mod mcp;
pub mod mcp_setup;
pub mod open;
pub mod plugins;
pub mod status;
pub mod uninstall;
pub mod update;

use std::io::Write;
use std::path::Path;

use nit_app::term::color as c;
use nit_app::types::now_ms;

pub(crate) fn say(line: &str) {
    // A closed stdout (nit status | head) is no failure.
    let _ = writeln!(std::io::stdout(), "{line}");
}

/// A coloured dot for a row: `green`, `yellow`, `red`, else an empty one.
#[must_use]
pub(crate) fn dot(tone: &str) -> String {
    match tone {
        "green" => c::green("●"),
        "yellow" => c::yellow("●"),
        "red" => c::red("●"),
        _ => c::dim("○"),
    }
}

/// One row of a command's report: its label, value and a dim detail.
pub(crate) fn row(label: &str, value: &str, detail: &str) {
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!("  {}", c::dim(detail))
    };
    say(&format!(
        "  {}{value}{detail}",
        c::dim(&format!("{label:<10}"))
    ));
}

/// How long ago `ms` was, as people say it.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
#[must_use]
pub(crate) fn ago(ms: i64) -> String {
    let m = ((now_ms() - ms) as f64 / 60_000.0).round() as i64;
    let round = |n: i64, by: i64| (n as f64 / by as f64).round() as i64;
    if m < 1 {
        "just now".into()
    } else if m < 60 {
        format!("{m}m ago")
    } else if m < 1440 {
        format!("{}h ago", round(m, 60))
    } else {
        format!("{}d ago", round(m, 1440))
    }
}

/// The bytes in a file, or in everything under a folder.
#[must_use]
pub(crate) fn size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    std::fs::read_dir(path).map_or(0, |d| d.flatten().map(|e| size(&e.path())).sum())
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
#[must_use]
pub(crate) fn mb(n: u64) -> String {
    if n < 1024 * 1024 {
        format!("{} KB", ((n as f64 / 1024.0).round() as u64).max(1))
    } else {
        format!("{:.1} MB", n as f64 / 1024.0 / 1024.0)
    }
}

/// Runs a command with the terminal, as if typed.
pub(crate) async fn interactive(cmd: &str, args: &[&str]) -> bool {
    tokio::process::Command::new(cmd)
        .args(args)
        .status()
        .await
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_times_read_as_people_say_them() {
        const HOUR: i64 = 60 * 60 * 1000;
        assert_eq!(mb(10), "1 KB");
        assert_eq!(mb(3 * 1024 * 1024 + 300_000), "3.3 MB");
        assert_eq!(ago(now_ms()), "just now");
        assert_eq!(ago(now_ms() - 5 * 60_000), "5m ago");
        assert_eq!(ago(now_ms() - 3 * 3_600_000), "3h ago");
        assert_eq!(ago(now_ms() - 48 * HOUR), "2d ago");
    }
}
