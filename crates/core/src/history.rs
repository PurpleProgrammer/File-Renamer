//! Applies a preview to disk, records what was done and can take it back.

use crate::engine::{Item, Status};
use crate::Error;
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    #[default]
    Move,
    Copy,
    Hardlink,
    Symlink,
    /// Changes nothing; reports what would happen.
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OnConflict {
    #[default]
    Skip,
    Overwrite,
    /// Append " (2)", " (3)", ... until the name is free.
    Index,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyReport {
    pub action: Action,
    pub done: Vec<Change>,
    pub skipped: Vec<Failure>,
    pub failed: Vec<Failure>,
    pub history_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub time: String,
    pub action: Action,
    pub changes: Vec<Change>,
    #[serde(default)]
    pub undone: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoReport {
    pub id: String,
    pub restored: usize,
    pub failed: Vec<Failure>,
}

const MAX_ENTRIES: usize = 200;

/// Marks a portable copy: with this file next to the program, settings and
/// history stay in the folder `data` beside it and nothing is written elsewhere.
pub const PORTABLE_MARKER: &str = "portable.txt";

fn portable_dir(exe: &Path) -> Option<PathBuf> {
    let folder = exe.parent()?;
    folder
        .join(PORTABLE_MARKER)
        .is_file()
        .then(|| folder.join("data"))
}

/// The data folder of a portable copy; `None` for an installed one.
pub fn portable_home() -> Option<PathBuf> {
    portable_dir(&std::env::current_exe().ok()?)
}

/// Folder for settings and history. `FILE_RENAMER_HOME` overrides everything;
/// a portable copy uses its own folder, an installed one the user's settings folder.
pub fn home() -> PathBuf {
    if let Some(dir) = std::env::var_os("FILE_RENAMER_HOME") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = portable_home() {
        return dir;
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("File Renamer")
}

fn history_file() -> PathBuf {
    home().join("history.json")
}

pub fn load() -> Vec<Entry> {
    fs::read(history_file())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(entries: &[Entry]) -> Result<(), Error> {
    fs::create_dir_all(home())?;
    let tmp = history_file().with_extension("json.tmp");
    fs::write(
        &tmp,
        serde_json::to_vec_pretty(entries).map_err(|e| Error::Other(e.to_string()))?,
    )?;
    fs::rename(tmp, history_file())?;
    Ok(())
}

fn same_ignoring_case(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn free_name(target: &Path) -> PathBuf {
    let stem = target
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = target.extension().and_then(|e| e.to_str());
    for n in 2..10_000 {
        let name = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = target.with_file_name(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    target.to_path_buf()
}

/// True when the folder lists the file with exactly this spelling.
fn spelled_on_disk(path: &Path) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    fs::read_dir(parent)
        .map(|entries| entries.flatten().any(|e| e.file_name() == name))
        .unwrap_or(false)
}

/// Renames by way of a temporary name and puts the file back if the second step fails.
fn rename_via_temporary(from: &Path, to: &Path) -> std::io::Result<()> {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let mut temporary = to.with_file_name(format!("{name}.renaming"));
    let mut n = 1;
    while temporary.exists() {
        n += 1;
        temporary = to.with_file_name(format!("{name}.renaming{n}"));
    }
    fs::rename(from, &temporary)?;
    if let Err(e) = fs::rename(&temporary, to) {
        let _ = fs::rename(&temporary, from);
        return Err(e);
    }
    Ok(())
}

/// Changes only upper and lower case of a name. Some network shares and drives
/// accept such a rename and keep the old spelling, so the result is checked on
/// disk and, if needed, reached through a temporary name.
fn change_case(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)?;
    if spelled_on_disk(to) {
        return Ok(());
    }
    rename_via_temporary(from, to)?;
    if spelled_on_disk(to) {
        Ok(())
    } else {
        Err(std::io::Error::other("case_not_changed"))
    }
}

fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if from != to && from.parent() == to.parent() && same_ignoring_case(from, to) {
        return change_case(from, to);
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        // Different drive: copy, then remove the original.
        Err(_) if from.exists() && !same_ignoring_case(from, to) => {
            fs::copy(from, to)?;
            fs::remove_file(from)
        }
        Err(e) => Err(e),
    }
}

fn symlink(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(from, to)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(from, to)
    }
}

/// Carries out the preview. Only items with a target that are `Ok` or `Conflict` are touched.
pub fn apply(items: &[Item], action: Action, on_conflict: OnConflict) -> ApplyReport {
    let mut report = ApplyReport {
        action,
        done: Vec::new(),
        skipped: Vec::new(),
        failed: Vec::new(),
        history_id: None,
    };
    for item in items {
        let Some(planned) = &item.target else {
            continue;
        };
        if !matches!(item.status, Status::Ok | Status::Conflict) {
            continue;
        }
        let from = &item.source;
        if !from.exists() {
            report.failed.push(Failure {
                path: from.clone(),
                reason: "source_missing".into(),
            });
            continue;
        }
        let mut to = planned.clone();
        // Where upper and lower case are different files, "a.txt" may already
        // exist beside "A.txt"; then the target is taken like any other.
        let case_only = same_ignoring_case(from, &to) && !(from != &to && spelled_on_disk(&to));
        let taken = !case_only
            && (to.exists()
                || (action == Action::Test
                    && report.done.iter().any(|c| same_ignoring_case(&c.to, &to))));
        if taken {
            match on_conflict {
                OnConflict::Skip => {
                    report.skipped.push(Failure {
                        path: from.clone(),
                        reason: "target_exists".into(),
                    });
                    continue;
                }
                OnConflict::Index => to = free_name(&to),
                OnConflict::Overwrite => {
                    if action != Action::Test {
                        if let Err(e) = fs::remove_file(&to) {
                            report.failed.push(Failure {
                                path: from.clone(),
                                reason: e.to_string(),
                            });
                            continue;
                        }
                    }
                }
            }
        }
        let result = (|| -> std::io::Result<()> {
            if action == Action::Test {
                return Ok(());
            }
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            match action {
                Action::Move => move_file(from, &to),
                Action::Copy => fs::copy(from, &to).map(|_| ()),
                Action::Hardlink => fs::hard_link(from, &to),
                Action::Symlink => symlink(from, &to),
                Action::Test => Ok(()),
            }
        })();
        match result {
            Ok(()) => report.done.push(Change {
                from: from.clone(),
                to,
            }),
            Err(e) => report.failed.push(Failure {
                path: from.clone(),
                reason: e.to_string(),
            }),
        }
    }
    if action != Action::Test && !report.done.is_empty() {
        report.history_id = record(action, &report.done).ok();
    }
    report
}

pub fn record(action: Action, changes: &[Change]) -> Result<String, Error> {
    let mut entries = load();
    let now = Local::now();
    let mut id = now.format("%Y%m%d-%H%M%S-%3f").to_string();
    while entries.iter().any(|e| e.id == id) {
        id.push('x');
    }
    entries.push(Entry {
        id: id.clone(),
        time: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        action,
        changes: changes.to_vec(),
        undone: false,
    });
    if entries.len() > MAX_ENTRIES {
        let extra = entries.len() - MAX_ENTRIES;
        entries.drain(..extra);
    }
    save(&entries)?;
    Ok(id)
}

/// Takes back one history entry; without an id, the most recent one that is still in effect.
pub fn undo(id: Option<&str>) -> Result<UndoReport, Error> {
    let mut entries = load();
    let index = match id {
        Some(id) => entries.iter().position(|e| e.id == id),
        None => entries.iter().rposition(|e| !e.undone),
    }
    .ok_or_else(|| Error::Other("nothing_to_undo".into()))?;
    if entries[index].undone {
        return Err(Error::Other("already_undone".into()));
    }
    let entry = entries[index].clone();
    let mut report = UndoReport {
        id: entry.id.clone(),
        restored: 0,
        failed: Vec::new(),
    };
    for change in entry.changes.iter().rev() {
        let result = (|| -> std::io::Result<()> {
            match entry.action {
                Action::Move => {
                    if change.from.exists() && !same_ignoring_case(&change.from, &change.to) {
                        return Err(std::io::Error::other("original_name_taken"));
                    }
                    if let Some(parent) = change.from.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    move_file(&change.to, &change.from)?;
                    remove_empty_parents(&change.to);
                    Ok(())
                }
                // The original was never touched; remove what was created.
                Action::Copy | Action::Hardlink | Action::Symlink => {
                    fs::remove_file(&change.to)?;
                    remove_empty_parents(&change.to);
                    Ok(())
                }
                Action::Test => Ok(()),
            }
        })();
        match result {
            Ok(()) => report.restored += 1,
            Err(e) => report.failed.push(Failure {
                path: change.to.clone(),
                reason: e.to_string(),
            }),
        }
    }
    entries[index].undone = report.failed.is_empty();
    save(&entries)?;
    Ok(report)
}

/// Removes folders that the rename created and the undo left empty.
fn remove_empty_parents(path: &Path) {
    let mut dir = path.parent();
    for _ in 0..4 {
        match dir {
            Some(d) if fs::remove_dir(d).is_ok() => dir = d.parent(),
            _ => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_that_only_changes_case_shows_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir
            .path()
            .join("INVINCIBLE s03e01 YOU'RE NOT LAUGHING NOW.mkv");
        let to = dir
            .path()
            .join("Invincible s03e01 You're Not Laughing Now.mkv");
        fs::write(&from, b"x").unwrap();
        move_file(&from, &to).unwrap();
        assert!(spelled_on_disk(&to));
        assert!(!spelled_on_disk(&from));

        // The way round a drive that ignores such a rename.
        rename_via_temporary(&to, &from).unwrap();
        assert!(spelled_on_disk(&from));
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "no temporary file is left behind");
    }

    #[test]
    fn an_uncertain_match_is_not_applied() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("Dune.mkv");
        let to = dir.path().join("Dune (2021).mkv");
        fs::write(&from, b"x").unwrap();
        let item = Item {
            source: from.clone(),
            target: Some(to.clone()),
            status: Status::Unsure,
            detail: "unsure".into(),
            matched: String::new(),
            group: "dune".into(),
        };
        let report = apply(&[item], Action::Test, OnConflict::Overwrite);
        assert!(report.done.is_empty() && report.failed.is_empty());
        assert!(from.exists() && !to.exists());
    }

    #[test]
    fn a_file_that_differs_only_in_case_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("NAME.txt");
        let to = dir.path().join("Name.txt");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();
        if fs::read_dir(dir.path()).unwrap().count() < 2 {
            // This drive ignores case: both names are one file.
            return;
        }
        let item = Item {
            source: from.clone(),
            target: Some(to.clone()),
            status: Status::Ok,
            detail: String::new(),
            matched: String::new(),
            group: String::new(),
        };
        let report = apply(&[item], Action::Test, OnConflict::Skip);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(fs::read(&to).unwrap(), b"old");
    }

    #[test]
    fn portable_copy_keeps_its_data_next_to_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("file-renamer.exe");
        assert_eq!(portable_dir(&exe), None);
        fs::write(dir.path().join(PORTABLE_MARKER), "").unwrap();
        assert_eq!(portable_dir(&exe), Some(dir.path().join("data")));
    }
}
