//! Watched folders: files that arrive there are renamed without being asked
//! for, as far as their match is certain.
//!
//! A folder is looked through at intervals. A file is taken up once it has
//! stood still between two looks and no other program holds it open, so that
//! a download in progress is left alone. Everything goes through the history
//! and can be taken back there.

use crate::archive;
use crate::engine::{self, Mode, Request, Status};
use crate::history::{self, home, Action, OnConflict};
use crate::provider::{Http, Source};
use crate::settings::Settings;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Watch {
    pub folder: PathBuf,
    pub mode: Mode,
    /// Where the renamed files go; missing means they stay in the folder.
    pub output: Option<PathBuf>,
    pub action: Action,
    pub enabled: bool,
    /// Unpack archives (ZIP, 7z, RAR) that arrive in the folder. Their files
    /// land beside them and are renamed like any other; the archive stays.
    pub unpack: bool,
}

impl Default for Watch {
    fn default() -> Self {
        Watch {
            folder: PathBuf::new(),
            mode: Mode::Movie,
            output: None,
            action: Action::Move,
            enabled: true,
            unpack: false,
        }
    }
}

/// A file that was looked at and left where it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    pub path: PathBuf,
    /// Why, in the words of [`engine::Item::detail`], e.g. `unsure`.
    pub reason: String,
}

/// What one look at a folder did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Pass {
    pub folder: PathBuf,
    pub done: Vec<history::Change>,
    pub history_id: Option<String>,
    /// Files that need the user: no match, an uncertain one, a taken name.
    pub waiting: Vec<Waiting>,
    /// Files that are still being written, or were not seen standing still yet.
    pub arriving: usize,
    /// Why nothing could be done at all, e.g. `folder_missing` or `offline`.
    pub error: String,
    /// Files that came out of archives at this look.
    #[serde(default)]
    pub unpacked: usize,
    /// Archives that could not be unpacked, e.g. `needs_password`.
    #[serde(default)]
    pub archives: Vec<Waiting>,
}

/// Size and time of the last change, in seconds.
type Stamp = (u64, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    let time = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some((meta.len(), time))
}

/// A file the watcher is finished with, until it changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Settled {
    path: PathBuf,
    size: u64,
    time: u64,
    /// Empty when the file was renamed or needs no new name.
    reason: String,
}

const DONE: &str = "";

/// What the watcher remembers between its looks.
#[derive(Debug, Default)]
pub struct Watcher {
    /// Files and how they looked at the last look.
    seen: HashMap<PathBuf, Stamp>,
    /// Files that are dealt with, by path. Kept on disk, so that a restart
    /// does not ask the online source about each of them again.
    settled: HashMap<PathBuf, Settled>,
}

/// Only one program at a time watches the folders: the app, or the command
/// line. The claim holds until the returned file is dropped.
pub fn claim() -> Option<fs::File> {
    let home = home();
    fs::create_dir_all(&home).ok()?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join("watch.lock"))
        .ok()?;
    file.try_lock().ok()?;
    Some(file)
}

fn memory_file(home: &Path) -> PathBuf {
    home.join("watched.json")
}

impl Watcher {
    pub fn load() -> Self {
        Self::load_from(&home())
    }

    fn load_from(home: &Path) -> Self {
        let settled: Vec<Settled> = fs::read(memory_file(home))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Watcher {
            seen: HashMap::new(),
            settled: settled.into_iter().map(|s| (s.path.clone(), s)).collect(),
        }
    }

    fn save_to(&self, home: &Path) {
        let mut list: Vec<&Settled> = self.settled.values().collect();
        list.sort_by(|a, b| a.path.cmp(&b.path));
        if let Ok(json) = serde_json::to_vec(&list) {
            let _ = fs::create_dir_all(home);
            let _ = fs::write(memory_file(home), json);
        }
    }

    fn settle(&mut self, path: &Path, reason: &str) {
        self.seen.remove(path);
        if let Some((size, time)) = stamp(path) {
            self.settled.insert(
                path.to_path_buf(),
                Settled {
                    path: path.to_path_buf(),
                    size,
                    time,
                    reason: reason.to_string(),
                },
            );
        }
    }

    /// The user has dealt with this file by hand; it no longer waits.
    pub fn handled(&mut self, path: &Path) {
        if self.settled.contains_key(path) || self.seen.contains_key(path) {
            self.settle(path, DONE);
        }
    }

    /// Unpacks the archives of the folder that have arrived completely, beside
    /// themselves. Returns every archive file there is, volumes included.
    fn unpack(&mut self, watch: &Watch, pass: &mut Pass) -> Vec<PathBuf> {
        let mut all = Vec::new();
        for path in archive::find(std::slice::from_ref(&watch.folder), true) {
            let volumes = archive::volumes(&path);
            all.extend(volumes.iter().cloned());
            let Some(now) = stamp(&path) else {
                continue;
            };
            if let Some(known) = self.settled.get(&path) {
                if (known.size, known.time) == now {
                    if known.reason != DONE {
                        pass.archives.push(Waiting {
                            path: path.clone(),
                            reason: known.reason.clone(),
                        });
                    }
                    continue;
                }
                self.settled.remove(&path);
            }
            // Every volume has to stand still, not only the first.
            let mut still = true;
            for volume in &volumes {
                match stamp(volume) {
                    Some(at) => {
                        if self.seen.insert(volume.clone(), at) != Some(at) || !is_free(volume) {
                            still = false;
                        }
                    }
                    None => still = false,
                }
            }
            if !still {
                pass.arriving += 1;
                continue;
            }
            match archive::extract(&path, None, None) {
                Ok(outcome) => {
                    pass.unpacked += outcome.files.len();
                    self.settle(&path, DONE);
                }
                // The other volumes may still be on their way.
                Err(reason) if reason == "missing_volume" => pass.arriving += 1,
                Err(reason) => {
                    self.settle(&path, &reason);
                    pass.archives.push(Waiting { path, reason });
                }
            }
        }
        all
    }

    /// Looks through one folder and renames what is ready.
    pub fn pass(&mut self, watch: &Watch, settings: &Settings, http: &dyn Http) -> Pass {
        let pass = self.pass_in(watch, settings, http, &home());
        self.save_to(&home());
        pass
    }

    fn pass_in(
        &mut self,
        watch: &Watch,
        settings: &Settings,
        http: &dyn Http,
        home: &Path,
    ) -> Pass {
        let mut pass = Pass {
            folder: watch.folder.clone(),
            ..Pass::default()
        };
        if !watch.folder.is_dir() {
            pass.error = "folder_missing".into();
            return pass;
        }
        if watch.mode == Mode::General || watch.action == Action::Test {
            pass.error = "nothing_to_do".into();
            return pass;
        }
        // First the archives, so that what they hold is seen in this same look.
        let packed = if watch.unpack {
            self.unpack(watch, &mut pass)
        } else {
            Vec::new()
        };
        let files = engine::expand_paths(std::slice::from_ref(&watch.folder), true, watch.mode);

        // Forget what is no longer there.
        let present: HashSet<&PathBuf> = files.iter().chain(&packed).collect();
        let gone = |path: &PathBuf| path.starts_with(&watch.folder) && !present.contains(path);
        self.seen.retain(|path, _| !gone(path));
        self.settled.retain(|path, _| !gone(path));

        let mut ready = Vec::new();
        for file in &files {
            let Some(now) = stamp(file) else {
                continue;
            };
            if let Some(known) = self.settled.get(file) {
                if (known.size, known.time) == now {
                    if known.reason != DONE {
                        pass.waiting.push(Waiting {
                            path: file.clone(),
                            reason: known.reason.clone(),
                        });
                    }
                    continue;
                }
                self.settled.remove(file);
            }
            if self.seen.insert(file.clone(), now) != Some(now) || !is_free(file) {
                pass.arriving += 1;
                continue;
            }
            ready.push(file.clone());
        }
        if ready.is_empty() {
            return pass;
        }

        let key = serde_json::to_value(watch.mode)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        let source = match watch.mode {
            Mode::Series => settings.series_source,
            _ => Source::Tmdb,
        };
        let request = Request {
            mode: watch.mode,
            files: ready.clone(),
            template: settings.templates.get(&key).cloned(),
            rules: Vec::new(),
            output: watch.output.clone(),
            source,
            language: settings.language.clone(),
            api_key: settings.source_key(source),
            tvdb_pin: settings.subscriber_pin(),
            query: None,
            id: None,
            picks: HashMap::new(),
            trust: false,
            episodes: HashMap::new(),
            acoustid_key: Some(settings.acoustid_key.clone()),
        };
        let items = match engine::plan(&request, http) {
            Ok(plan) => plan.items,
            Err(e) => {
                pass.error = e.to_string();
                pass.arriving += ready.len();
                return pass;
            }
        };

        let sure: Vec<engine::Item> = items
            .iter()
            .filter(|item| item.status == Status::Ok)
            .cloned()
            .collect();
        let report = history::apply_in(home, &sure, watch.action, OnConflict::Skip, false);
        let renamed: HashMap<&PathBuf, &PathBuf> =
            report.done.iter().map(|c| (&c.from, &c.to)).collect();

        for item in &items {
            // Trouble that passes by itself is tried again at the next look.
            let code = item.detail.split(':').next().unwrap_or("");
            let passing = code.starts_with("http_")
                || matches!(
                    code,
                    "offline"
                        | "rate_limited"
                        | "missing_api_key"
                        | "api_key_rejected"
                        | "missing_tvdb_key"
                        | "tvdb_key_rejected"
                );
            if let Some(to) = renamed.get(&item.source) {
                self.settle(to, DONE);
                // A copy or link leaves the original behind; it is done as well.
                self.settle(&item.source, DONE);
            } else if item.status == Status::Unchanged {
                self.settle(&item.source, DONE);
            } else if passing {
                if pass.error.is_empty() {
                    pass.error = item.detail.clone();
                }
                pass.arriving += 1;
            } else {
                let reason = match report.failed.iter().find(|f| f.path == item.source) {
                    Some(failure) => failure.reason.clone(),
                    None if item.status == Status::Ok => report
                        .skipped
                        .iter()
                        .find(|f| f.path == item.source)
                        .map_or("target_exists".to_string(), |f| f.reason.clone()),
                    None if item.detail.is_empty() => "no_match".to_string(),
                    None => item.detail.clone(),
                };
                self.settle(&item.source, &reason);
                pass.waiting.push(Waiting {
                    path: item.source.clone(),
                    reason,
                });
            }
        }
        pass.done = report.done;
        pass.history_id = report.history_id;
        pass
    }
}

/// Whether no other program has the file open. Where the system does not
/// tell, standing still between two looks has to do.
#[cfg(windows)]
fn is_free(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .is_ok()
}

#[cfg(not(windows))]
fn is_free(_path: &Path) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testing::FakeHttp;
    use serde_json::json;

    fn settings() -> Settings {
        Settings {
            tmdb_key: "key".into(),
            ..Settings::default()
        }
    }

    fn films() -> FakeHttp {
        FakeHttp::new(vec![
            (
                "query=heat",
                json!({"results": [{"id": 3, "title": "Heat", "original_title": "Heat", "release_date": "1995-12-15", "vote_count": 7000}]}),
            ),
            (
                "query=dune",
                json!({"results": [
                    {"id": 1, "title": "Dune", "original_title": "Dune", "release_date": "2021-09-15", "vote_count": 12000},
                    {"id": 2, "title": "Dune", "original_title": "Dune", "release_date": "1984-12-14", "vote_count": 3000},
                ]}),
            ),
            ("query=", json!({"results": []})),
        ])
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = walkdir::WalkDir::new(dir)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| {
                e.path()
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_is_renamed_once_it_stands_still() {
        let home = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("heat.1995.mkv"), b"x").unwrap();
        fs::write(dir.path().join("heat.1995.de.srt"), b"x").unwrap();
        fs::write(dir.path().join("heat.1995.mkv.part"), b"x").unwrap();
        let watch = Watch {
            folder: dir.path().to_path_buf(),
            ..Watch::default()
        };
        let http = films();
        let mut watcher = Watcher::default();

        // The first look only takes note: the files may still be growing.
        let first = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!((first.done.len(), first.arriving), (0, 2));
        assert!(http.calls.lock().unwrap().is_empty());

        let second = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!(second.done.len(), 2);
        assert!(second.history_id.is_some());
        assert_eq!(
            names(dir.path()),
            [
                "Heat (1995).de.srt",
                "Heat (1995).mkv",
                "heat.1995.mkv.part"
            ]
        );

        // What is done is left alone, and the source is not asked again.
        let asked = http.calls.lock().unwrap().len();
        let third = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!(
            (third.done.len(), third.arriving, third.waiting.len()),
            (0, 0, 0)
        );
        assert_eq!(http.calls.lock().unwrap().len(), asked);
    }

    #[test]
    fn an_archive_that_arrives_is_unpacked_and_its_file_renamed() {
        use std::io::Write;
        let home = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let packed = dir.path().join("heat.1995.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&packed).unwrap());
        zip.start_file("heat.1995.mkv", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"film").unwrap();
        zip.finish().unwrap();
        fs::write(dir.path().join("broken.zip"), b"not a zip").unwrap();
        let mut watch = Watch {
            folder: dir.path().to_path_buf(),
            ..Watch::default()
        };
        let http = films();
        let mut watcher = Watcher::default();

        // Without the setting, archives are left alone.
        for _ in 0..2 {
            let pass = watcher.pass_in(&watch, &settings(), &http, home.path());
            assert_eq!((pass.unpacked, pass.archives.len()), (0, 0));
        }

        watch.unpack = true;
        let first = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!((first.unpacked, first.arriving), (0, 2));
        let second = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!(second.unpacked, 1);
        assert_eq!(second.archives[0].reason, "damaged");
        // The film was seen for the first time just now; the next look renames it.
        let third = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!(third.done.len(), 1);
        assert_eq!(
            names(dir.path()),
            ["Heat (1995).mkv", "broken.zip", "heat.1995.zip"]
        );
        // The archive is not unpacked a second time; the broken one keeps waiting.
        let fourth = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!((fourth.unpacked, fourth.archives.len()), (0, 1));
    }

    #[test]
    fn a_file_that_changes_is_not_touched() {
        let home = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("heat.1995.mkv");
        let watch = Watch {
            folder: dir.path().to_path_buf(),
            ..Watch::default()
        };
        let http = films();
        let mut watcher = Watcher::default();
        for size in 1..4 {
            fs::write(&file, vec![0u8; size]).unwrap();
            let pass = watcher.pass_in(&watch, &settings(), &http, home.path());
            assert_eq!((pass.done.len(), pass.arriving), (0, 1));
        }
        let pass = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!(pass.done.len(), 1);
    }

    #[test]
    fn an_uncertain_or_unknown_file_waits_for_the_user() {
        let home = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("dune.mkv"), b"x").unwrap();
        fs::write(dir.path().join("holiday clip.mkv"), b"x").unwrap();
        let watch = Watch {
            folder: dir.path().to_path_buf(),
            ..Watch::default()
        };
        let http = films();
        let mut watcher = Watcher::default();
        watcher.pass_in(&watch, &settings(), &http, home.path());
        let pass = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert!(pass.done.is_empty());
        let reasons: Vec<&str> = pass.waiting.iter().map(|w| w.reason.as_str()).collect();
        assert_eq!(reasons, ["unsure", "no_match"]);
        assert_eq!(names(dir.path()), ["dune.mkv", "holiday clip.mkv"]);

        // They are named again at each look, without asking the source.
        let asked = http.calls.lock().unwrap().len();
        let again = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!(again.waiting, pass.waiting);
        assert_eq!(http.calls.lock().unwrap().len(), asked);

        // Once the user has linked a file elsewhere by hand it waits no more.
        watcher.handled(&dir.path().join("dune.mkv"));
        let after = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!(after.waiting.len(), 1);
        assert_eq!(after.waiting[0].reason, "no_match");
    }

    #[test]
    fn linked_files_are_remembered_across_a_restart() {
        let home = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let library = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("heat.1995.mkv"), b"x").unwrap();
        let watch = Watch {
            folder: dir.path().to_path_buf(),
            output: Some(library.path().to_path_buf()),
            action: Action::Copy,
            ..Watch::default()
        };
        let http = films();
        let mut watcher = Watcher::default();
        watcher.pass_in(&watch, &settings(), &http, home.path());
        let pass = watcher.pass_in(&watch, &settings(), &http, home.path());
        assert_eq!(pass.done.len(), 1);
        assert_eq!(names(library.path()), ["Heat (1995).mkv"]);
        assert_eq!(names(dir.path()), ["heat.1995.mkv"]);
        watcher.save_to(home.path());
        assert!(Watcher::load_from(home.path()).settled.len() >= 2);

        // After a restart the original is neither copied nor reported again.
        let mut watcher = Watcher::load_from(home.path());
        let asked = http.calls.lock().unwrap().len();
        for _ in 0..2 {
            let pass = watcher.pass_in(&watch, &settings(), &http, home.path());
            assert_eq!(
                (pass.done.len(), pass.waiting.len(), pass.arriving),
                (0, 0, 0)
            );
        }
        assert_eq!(http.calls.lock().unwrap().len(), asked);
    }

    #[test]
    fn trouble_that_passes_is_tried_again() {
        let home = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("heat.1995.mkv"), b"x").unwrap();
        let watch = Watch {
            folder: dir.path().to_path_buf(),
            ..Watch::default()
        };
        let mut watcher = Watcher::default();
        struct Offline;
        impl Http for Offline {
            fn get(&self, _: &str, _: Option<&str>) -> Result<serde_json::Value, crate::Error> {
                Err(crate::Error::Http("offline: no route to host".into()))
            }
        }
        let offline = Offline;
        watcher.pass_in(&watch, &settings(), &offline, home.path());
        let pass = watcher.pass_in(&watch, &settings(), &offline, home.path());
        assert!(pass.done.is_empty() && pass.waiting.is_empty());
        assert_eq!(pass.error, "offline");
        let pass = watcher.pass_in(&watch, &settings(), &films(), home.path());
        assert_eq!(pass.done.len(), 1);

        let missing = Watch {
            folder: dir.path().join("nowhere"),
            ..Watch::default()
        };
        let pass = watcher.pass_in(&missing, &settings(), &films(), home.path());
        assert_eq!(pass.error, "folder_missing");
    }
}
