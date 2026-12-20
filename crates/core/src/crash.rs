//! Crash reports that the user can look at and send.
//!
//! When the program panics, [`install`] writes what happened into the folder
//! `crashes` beside the settings. On the next start the app finds the report
//! with [`pending`] and offers it: copy the text, or open a prefilled issue
//! on GitHub. Nothing is ever sent without the user doing so.

use chrono::Local;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Where new issues of the project are opened.
pub const ISSUES: &str = "https://github.com/PurpleProgrammer/Renovo/issues/new";

/// Kept at most; older reports are removed.
const KEEP: usize = 10;
/// Lines of the error log of the interface that a report carries.
const UI_LINES: usize = 20;
/// Size the error log of the interface is cut back to.
const UI_LOG_MAX: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    /// The file name, e.g. `crash-20261220-153012-123.txt`.
    pub id: String,
    pub text: String,
}

fn folder(home: &Path) -> PathBuf {
    home.join("crashes")
}

/// Version and system, the head of every report.
pub fn about(program: &str) -> String {
    format!(
        "{program} {}\nSystem: {} {}\n",
        crate::VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// Writes a report for every panic from now on, then lets the panic go on
/// as before. `program` names the part that crashed, e.g. "Renovo app".
pub fn install(program: &'static str) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let place = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let _ = write_in(
            &crate::history::home(),
            program,
            &format!("Panic in thread '{thread}' at {place}:\n{message}\n"),
        );
        previous(info);
    }));
}

/// Writes a report and returns its id.
pub fn write(program: &str, what: &str) -> std::io::Result<String> {
    write_in(&crate::history::home(), program, what)
}

fn write_in(home: &Path, program: &str, what: &str) -> std::io::Result<String> {
    let dir = folder(home);
    fs::create_dir_all(&dir)?;
    let now = Local::now();
    let id = format!("crash-{}.txt", now.format("%Y%m%d-%H%M%S-%3f"));
    let mut text = about(program);
    text.push_str(&format!(
        "Time: {}\n\n{what}",
        now.format("%Y-%m-%d %H:%M:%S")
    ));
    let ui = ui_errors(home);
    if !ui.is_empty() {
        text.push_str("\nLast errors of the interface:\n");
        text.push_str(&ui);
    }
    fs::write(dir.join(&id), text)?;
    tidy(&dir);
    Ok(id)
}

/// Notes an error of the interface (a script error in the window). It does
/// not stop the app, so it only goes into the next report.
pub fn note_ui_error(line: &str) -> std::io::Result<()> {
    note_ui_error_in(&crate::history::home(), line)
}

fn note_ui_error_in(home: &Path, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = folder(home);
    fs::create_dir_all(&dir)?;
    let log = dir.join("interface.log");
    if fs::metadata(&log).is_ok_and(|m| m.len() > UI_LOG_MAX) {
        let text = fs::read_to_string(&log).unwrap_or_default();
        let keep: Vec<&str> = text.lines().rev().take(UI_LINES).collect();
        let kept: String = keep.into_iter().rev().map(|l| format!("{l}\n")).collect();
        fs::write(&log, kept)?;
    }
    let one_line = line.replace(['\r', '\n'], " ");
    let mut file = fs::OpenOptions::new().create(true).append(true).open(log)?;
    writeln!(
        file,
        "{} {}",
        Local::now().format("%Y-%m-%d %H:%M:%S"),
        one_line.chars().take(500).collect::<String>()
    )
}

fn ui_errors(home: &Path) -> String {
    let text = fs::read_to_string(folder(home).join("interface.log")).unwrap_or_default();
    let lines: Vec<&str> = text.lines().rev().take(UI_LINES).collect();
    lines.into_iter().rev().map(|l| format!("{l}\n")).collect()
}

/// Removes the oldest reports beyond [`KEEP`].
fn tidy(dir: &Path) {
    let mut reports = list(dir);
    reports.sort();
    let extra = reports.len().saturating_sub(KEEP);
    for name in &reports[..extra] {
        let _ = fs::remove_file(dir.join(name));
        let _ = fs::remove_file(dir.join(format!("{name}.seen")));
    }
}

fn list(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with("crash-") && n.ends_with(".txt"))
                .collect()
        })
        .unwrap_or_default()
}

/// The newest report the user has not seen yet.
pub fn pending() -> Option<Report> {
    pending_in(&crate::history::home())
}

fn pending_in(home: &Path) -> Option<Report> {
    let dir = folder(home);
    let mut reports = list(&dir);
    reports.sort();
    let id = reports
        .into_iter()
        .rev()
        .find(|name| !dir.join(format!("{name}.seen")).exists())?;
    let text = fs::read_to_string(dir.join(&id)).ok()?;
    Some(Report { id, text })
}

/// The user has seen the report: it is not offered again, but stays in the
/// folder for a while.
pub fn seen(id: &str) -> std::io::Result<()> {
    seen_in(&crate::history::home(), id)
}

fn seen_in(home: &Path, id: &str) -> std::io::Result<()> {
    // Only names this module wrote; nothing outside the folder.
    if !id.starts_with("crash-") || id.contains(['/', '\\']) || id.contains("..") {
        return Err(std::io::Error::other("bad_report"));
    }
    let dir = folder(home);
    for name in list(&dir) {
        if name.as_str() <= id {
            fs::write(dir.join(format!("{name}.seen")), b"")?;
        }
    }
    Ok(())
}

/// A link that opens a new issue on GitHub with the report filled in. The
/// text is cut so that the link stays short enough for every browser.
pub fn issue_url(title: &str, text: &str) -> String {
    const MAX_BODY: usize = 6000;
    let mut body = String::from("**What did you do just before?**\n\n\n\n**Report**\n\n```\n");
    let cut: String = text.chars().take(MAX_BODY).collect();
    body.push_str(&cut);
    if cut.len() < text.len() {
        body.push_str("\n(cut)");
    }
    body.push_str("\n```\n");
    format!(
        "{ISSUES}?labels=crash&title={}&body={}",
        encode(title),
        encode(&body)
    )
}

/// Percent-encoding for a query value.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_offered_once() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert!(pending_in(home).is_none());
        note_ui_error_in(home, "TypeError: x is undefined\n at app.js:12").unwrap();
        let id = write_in(home, "Renovo app", "Panic at main.rs:1:\nboom\n").unwrap();
        let report = pending_in(home).unwrap();
        assert_eq!(report.id, id);
        assert!(report
            .text
            .starts_with(&format!("Renovo app {}", crate::VERSION)));
        assert!(report.text.contains("boom"));
        // The error of the interface is on one line.
        assert!(report
            .text
            .contains("TypeError: x is undefined  at app.js:12"));

        seen_in(home, &id).unwrap();
        assert!(pending_in(home).is_none());
        assert!(seen_in(home, "../settings.json").is_err());
    }

    #[test]
    fn only_the_newest_reports_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let crashes = folder(dir.path());
        fs::create_dir_all(&crashes).unwrap();
        for n in 0..15 {
            fs::write(crashes.join(format!("crash-2026010{n:02}.txt")), "x").unwrap();
        }
        tidy(&crashes);
        let mut left = list(&crashes);
        left.sort();
        assert_eq!(left.len(), KEEP);
        assert_eq!(left[0], "crash-202601005.txt");
    }

    #[test]
    fn the_issue_link_is_encoded_and_short() {
        let url = issue_url("Crash: boom", &"ä & b\n".repeat(5000));
        assert!(url.starts_with(ISSUES));
        assert!(url.contains("title=Crash%3A%20boom"));
        assert!(!url.contains(' ') && !url.contains('\n'));
        assert!(url.len() < 60_000);
        assert!(url.contains("%28cut%29"));
    }
}
