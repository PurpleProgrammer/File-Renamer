//! Reorders, removes and marks the tracks of many Matroska files at once.
//!
//! The work is done by MKVToolNix, which has to be installed: `mkvmerge`
//! reads the tracks and writes a file with a new track order, `mkvpropedit`
//! changes flags, languages and names in place, without writing the file anew.
//!
//! All files of a batch are meant to hold the same tracks. One of them is the
//! model the user arranges; a file whose tracks differ from it is left alone.

use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const TRACK_EXT: &[&str] = &["mkv", "mka", "mks"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Video,
    Audio,
    Subtitles,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// The track's id for mkvmerge: its position in the file, from 0.
    pub id: u32,
    /// The track number in the file's headers, for mkvpropedit.
    pub number: u32,
    pub kind: Kind,
    pub codec: String,
    /// The language as an IETF tag ("de", "en", "de-CH"); "und" when unknown.
    pub language: String,
    pub name: String,
    pub default: bool,
    pub forced: bool,
    /// Audio channels; 0 for other tracks.
    pub channels: u32,
}

/// How one track is wanted. A layout lists every track of the model file,
/// in the order they are to have.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wanted {
    pub id: u32,
    pub keep: bool,
    pub default: bool,
    pub forced: bool,
    pub language: String,
    pub name: String,
}

impl Wanted {
    /// The track as it is now, unchanged.
    pub fn from_track(track: &Track) -> Self {
        Wanted {
            id: track.id,
            keep: true,
            default: track.default,
            forced: track.forced,
            language: track.language.clone(),
            name: track.name.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// The file was already as wanted.
    Unchanged,
    /// Flags, languages or names were changed in place.
    Edited,
    /// The file was written anew, with the new track order.
    Remuxed,
}

/// What [`apply`] did to one file, and what the history needs to take it back.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Applied {
    pub outcome: Outcome,
    /// Where the result is: the file itself, or its copy in the output folder.
    pub target: PathBuf,
    /// For [`crate::history::note_tracks`]; `None` when nothing changed.
    #[serde(skip)]
    pub change: Option<crate::history::Change>,
}

/// Where MKVToolNix is installed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tools {
    pub mkvmerge: PathBuf,
    pub mkvpropedit: PathBuf,
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

impl Tools {
    /// Looks in `folder` (a setting, may be empty), then on the PATH, then
    /// where the installers of MKVToolNix put it.
    pub fn find(folder: &str) -> Option<Tools> {
        let mut places: Vec<PathBuf> = Vec::new();
        let folder = folder.trim();
        if !folder.is_empty() {
            places.push(PathBuf::from(folder));
        }
        if let Some(path) = std::env::var_os("PATH") {
            places.extend(std::env::split_paths(&path));
        }
        places.extend(default_places());
        places.into_iter().find_map(|dir| {
            let tools = Tools {
                mkvmerge: dir.join(exe("mkvmerge")),
                mkvpropedit: dir.join(exe("mkvpropedit")),
            };
            (tools.mkvmerge.is_file() && tools.mkvpropedit.is_file()).then_some(tools)
        })
    }

    /// The version line of mkvmerge, e.g. "mkvmerge v82.0 ('…') 64-bit".
    pub fn version(&self) -> Option<String> {
        let output = command(&self.mkvmerge).arg("--version").output().ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        text.lines().next().map(|line| line.trim().to_string())
    }
}

fn default_places() -> Vec<PathBuf> {
    let mut places = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(dir) = std::env::var_os(var) {
                places.push(PathBuf::from(dir).join("MKVToolNix"));
            }
        }
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            places.push(PathBuf::from(dir).join("Programs").join("MKVToolNix"));
        }
        places.push(PathBuf::from(r"C:\Program Files\MKVToolNix"));
    } else if cfg!(target_os = "macos") {
        // The app's folder name carries the version: MKVToolNix-82.0.app.
        if let Ok(entries) = std::fs::read_dir("/Applications") {
            let mut apps: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("MKVToolNix") && n.ends_with(".app"))
                })
                .collect();
            apps.sort();
            places.extend(apps.into_iter().rev().map(|a| a.join("Contents/MacOS")));
        }
        places.push(PathBuf::from("/opt/homebrew/bin"));
        places.push(PathBuf::from("/usr/local/bin"));
    } else {
        places.push(PathBuf::from("/usr/bin"));
        places.push(PathBuf::from("/usr/local/bin"));
    }
    places
}

/// A command that opens no console window on Windows.
fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The Matroska files among `paths`; folders are searched, with `recursive`
/// also their subfolders.
pub fn find(paths: &[PathBuf], recursive: bool) -> Vec<PathBuf> {
    crate::engine::expand_paths(paths, recursive, crate::engine::Mode::General)
        .into_iter()
        .filter(|p| TRACK_EXT.contains(&crate::media::extension(p).as_str()))
        .filter(|p| !is_work_file(p))
        .collect()
}

/// The tracks of a file, in the order they are stored.
///
/// Fails with `not_matroska`, or with what mkvmerge says.
pub fn read(tools: &Tools, path: &Path) -> Result<Vec<Track>, String> {
    let output = command(&tools.mkvmerge)
        .arg("-J")
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|_| "unreadable".to_string())?;
    parse_identification(&json)
}

fn parse_identification(json: &serde_json::Value) -> Result<Vec<Track>, String> {
    let recognized = json["container"]["recognized"].as_bool().unwrap_or(false);
    if !recognized {
        let error = json["errors"][0].as_str().unwrap_or("unreadable");
        return Err(error.to_string());
    }
    if json["container"]["type"].as_str() != Some("Matroska") {
        return Err("not_matroska".into());
    }
    let mut tracks = Vec::new();
    for track in json["tracks"].as_array().into_iter().flatten() {
        let kind = match track["type"].as_str() {
            Some("video") => Kind::Video,
            Some("audio") => Kind::Audio,
            Some("subtitles") => Kind::Subtitles,
            _ => continue,
        };
        let p = &track["properties"];
        let text = |key: &str| p[key].as_str().unwrap_or("").to_string();
        let language = Some(text("language_ietf"))
            .filter(|l| !l.is_empty())
            .or_else(|| Some(text("language")).filter(|l| !l.is_empty()))
            .unwrap_or_else(|| "und".into());
        tracks.push(Track {
            id: track["id"].as_u64().unwrap_or(0) as u32,
            number: p["number"].as_u64().unwrap_or(0) as u32,
            kind,
            codec: track["codec"].as_str().unwrap_or("").to_string(),
            language,
            name: text("track_name"),
            default: p["default_track"].as_bool().unwrap_or(false),
            forced: p["forced_track"].as_bool().unwrap_or(false),
            channels: p["audio_channels"].as_u64().unwrap_or(0) as u32,
        });
    }
    Ok(tracks)
}

/// Whether two files hold the same tracks: same kinds, codecs and languages
/// in the same order. Flags and names may differ; they are set anyway.
pub fn same_tracks(a: &[Track], b: &[Track]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.id == b.id && a.kind == b.kind && a.codec == b.codec && a.language == b.language
        })
}

/// Checks a layout against the model's tracks: every track named once, at
/// least one kept.
pub fn check_layout(model: &[Track], layout: &[Wanted]) -> Result<(), String> {
    let mut ids: Vec<u32> = layout.iter().map(|w| w.id).collect();
    ids.sort_unstable();
    let mut known: Vec<u32> = model.iter().map(|t| t.id).collect();
    known.sort_unstable();
    if ids != known {
        return Err("bad_layout".into());
    }
    if !layout.iter().any(|w| w.keep) {
        return Err("nothing_kept".into());
    }
    Ok(())
}

/// Whether the layout needs the file written anew: a track removed or moved.
pub fn needs_remux(tracks: &[Track], layout: &[Wanted]) -> bool {
    layout.iter().any(|w| !w.keep) || layout.iter().map(|w| w.id).ne(tracks.iter().map(|t| t.id))
}

fn bit(on: bool) -> &'static str {
    if on {
        "1"
    } else {
        "0"
    }
}

/// The arguments for mkvpropedit that bring `tracks` to `layout`; empty when
/// nothing is to change.
fn edit_args(tracks: &[Track], layout: &[Wanted]) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    for wanted in layout {
        let Some(track) = tracks.iter().find(|t| t.id == wanted.id) else {
            continue;
        };
        let mut sets: Vec<OsString> = Vec::new();
        if track.default != wanted.default {
            sets.extend([
                "--set".into(),
                format!("flag-default={}", bit(wanted.default)).into(),
            ]);
        }
        if track.forced != wanted.forced {
            sets.extend([
                "--set".into(),
                format!("flag-forced={}", bit(wanted.forced)).into(),
            ]);
        }
        let language = wanted.language.trim();
        if !language.is_empty() && track.language != language {
            sets.extend(["--set".into(), format!("language={language}").into()]);
        }
        let name = wanted.name.trim();
        if track.name != name {
            if name.is_empty() {
                sets.extend(["--delete".into(), "name".into()]);
            } else {
                sets.extend(["--set".into(), format!("name={name}").into()]);
            }
        }
        if !sets.is_empty() {
            args.extend(["--edit".into(), format!("track:@{}", track.number).into()]);
            args.extend(sets);
        }
    }
    args
}

/// The arguments for mkvmerge that write `input` to `output` with the
/// tracks as the layout wants them.
fn remux_args(input: &Path, output: &Path, layout: &[Wanted], tracks: &[Track]) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["-o".into(), output.into()];
    let kind = |id: u32| tracks.iter().find(|t| t.id == id).map(|t| t.kind);
    for (k, select, none) in [
        (Kind::Video, "--video-tracks", "--no-video"),
        (Kind::Audio, "--audio-tracks", "--no-audio"),
        (Kind::Subtitles, "--subtitle-tracks", "--no-subtitles"),
    ] {
        let of_kind: Vec<&Wanted> = layout.iter().filter(|w| kind(w.id) == Some(k)).collect();
        if of_kind.is_empty() || of_kind.iter().all(|w| w.keep) {
            continue;
        }
        let kept: Vec<String> = of_kind
            .iter()
            .filter(|w| w.keep)
            .map(|w| w.id.to_string())
            .collect();
        if kept.is_empty() {
            args.push(none.into());
        } else {
            args.extend([select.into(), kept.join(",").into()]);
        }
    }
    for wanted in layout.iter().filter(|w| w.keep) {
        let id = wanted.id;
        args.extend([
            "--default-track-flag".into(),
            format!("{id}:{}", bit(wanted.default)).into(),
            "--forced-display-flag".into(),
            format!("{id}:{}", bit(wanted.forced)).into(),
            "--track-name".into(),
            format!("{id}:{}", wanted.name.trim()).into(),
        ]);
        let language = wanted.language.trim();
        if !language.is_empty() {
            args.extend(["--language".into(), format!("{id}:{language}").into()]);
        }
    }
    args.push(input.into());
    let order: Vec<String> = layout
        .iter()
        .filter(|w| w.keep)
        .map(|w| format!("0:{}", w.id))
        .collect();
    args.extend(["--track-order".into(), order.join(",").into()]);
    args
}

/// The file mkvmerge writes to before it takes the original's place.
fn work_file(target: &Path) -> PathBuf {
    let stem = target.file_stem().unwrap_or_default().to_string_lossy();
    let ext = target.extension().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!("{stem}.tracks-part.{ext}"))
}

fn is_work_file(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.ends_with(".tracks-part"))
}

/// Brings one file to the layout of the model.
///
/// When only flags, languages or names change, the file is changed in place.
/// When tracks are moved or removed, mkvmerge writes a new file: into
/// `output` when given (the original stays), else beside the original, which
/// then goes to the recycle bin. On a drive without one the original stays
/// and the new file is removed again (`no_trash`), unless `without_trash`
/// allows deleting it for good.
///
/// `progress` hears the percentage while a file is written anew.
///
/// Fails with a code: `different_tracks`, `bad_layout`, `nothing_kept`,
/// `target_exists`, `no_trash`, or what MKVToolNix says.
pub fn apply(
    tools: &Tools,
    path: &Path,
    model: &[Track],
    layout: &[Wanted],
    output: Option<&Path>,
    without_trash: bool,
    progress: impl FnMut(u8),
) -> Result<Applied, String> {
    check_layout(model, layout)?;
    let tracks = read(tools, path)?;
    if !same_tracks(model, &tracks) {
        return Err("different_tracks".into());
    }
    write(
        tools,
        path,
        &tracks,
        layout,
        output,
        without_trash,
        progress,
    )
}

/// Brings one file to the arrangement a preset asks for. Each file is
/// arranged on its own, so the files need not hold the same tracks.
///
/// Fails like [`apply`], and with `no_audio_left`.
pub fn apply_preset(
    tools: &Tools,
    path: &Path,
    preset: &crate::track_presets::Preset,
    output: Option<&Path>,
    without_trash: bool,
    progress: impl FnMut(u8),
) -> Result<Applied, String> {
    let tracks = read(tools, path)?;
    let plan = preset.plan(&tracks)?;
    check_layout(&tracks, &plan.layout)?;
    write(
        tools,
        path,
        &tracks,
        &plan.layout,
        output,
        without_trash,
        progress,
    )
}

/// Whether `layout` changes anything about `tracks`.
pub fn changes(tracks: &[Track], layout: &[Wanted]) -> bool {
    needs_remux(tracks, layout) || !edit_args(tracks, layout).is_empty()
}

/// Sets flags, languages and names of a file back to how `before` had
/// them, for the undo of a change in place. Fails with `different_tracks`
/// when the file no longer holds the same tracks.
pub fn set_back(tools: &Tools, path: &Path, before: &[Track]) -> Result<(), String> {
    let now = read(tools, path)?;
    let same_order = now.len() == before.len()
        && now
            .iter()
            .zip(before)
            .all(|(a, b)| a.id == b.id && a.kind == b.kind && a.codec == b.codec);
    if !same_order {
        return Err("different_tracks".into());
    }
    let layout: Vec<Wanted> = before.iter().map(Wanted::from_track).collect();
    let mut args: Vec<OsString> = vec![path.into()];
    let edits = edit_args(&now, &layout);
    if edits.is_empty() {
        return Ok(());
    }
    args.extend(edits);
    run(&tools.mkvpropedit, &args, |_| {})
}

/// Brings a file whose tracks are `tracks` to `layout`.
fn write(
    tools: &Tools,
    path: &Path,
    tracks: &[Track],
    layout: &[Wanted],
    output: Option<&Path>,
    without_trash: bool,
    mut progress: impl FnMut(u8),
) -> Result<Applied, String> {
    let file_name = path.file_name().ok_or("bad_path")?;
    let target = output.map(|dir| dir.join(file_name));
    if let Some(target) = &target {
        if target.exists() {
            return Err("target_exists".into());
        }
    }

    if !needs_remux(tracks, layout) {
        let edits = edit_args(tracks, layout);
        let unchanged = |target: PathBuf| Applied {
            outcome: Outcome::Unchanged,
            target,
            change: None,
        };
        let edit_in = match &target {
            None if edits.is_empty() => return Ok(unchanged(path.to_path_buf())),
            None => path.to_path_buf(),
            // The original stays as it is; the copy is changed.
            Some(target) => {
                if let Err(e) = std::fs::copy(path, target) {
                    // No half-written copy stays behind, e.g. on a full drive.
                    let _ = std::fs::remove_file(target);
                    return Err(e.to_string());
                }
                if edits.is_empty() {
                    return Ok(unchanged(target.clone()));
                }
                target.clone()
            }
        };
        let mut args: Vec<OsString> = vec![edit_in.clone().into()];
        args.extend(edits);
        let result = run(&tools.mkvpropedit, &args, |_| {});
        if result.is_err() {
            if let Some(target) = &target {
                let _ = std::fs::remove_file(target);
            }
        }
        return result.map(|()| Applied {
            outcome: Outcome::Edited,
            change: Some(crate::history::Change {
                from: path.to_path_buf(),
                to: edit_in.clone(),
                replaced: false,
                lost: false,
                tracks: Some(tracks.to_vec()),
            }),
            target: edit_in,
        });
    }

    let part = work_file(target.as_deref().unwrap_or(path));
    if part.exists() {
        std::fs::remove_file(&part).map_err(|e| e.to_string())?;
    }
    let args = remux_args(path, &part, layout, tracks);
    if let Err(e) = run(&tools.mkvmerge, &args, &mut progress) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let (place, lost) = match &target {
        Some(target) => (target.clone(), false),
        None => match crate::history::discard(path, without_trash) {
            Ok(lost) => (path.to_path_buf(), lost),
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        },
    };
    std::fs::rename(&part, &place).map_err(|e| e.to_string())?;
    Ok(Applied {
        outcome: Outcome::Remuxed,
        change: Some(crate::history::Change {
            from: path.to_path_buf(),
            to: place.clone(),
            replaced: target.is_none() && !lost,
            lost,
            tracks: Some(tracks.to_vec()),
        }),
        target: place,
    })
}

/// Runs a tool of MKVToolNix in its GUI mode and passes the percentages it
/// reports on. Exit code 1 means warnings only; the file is fine.
fn run(program: &Path, args: &[OsString], mut progress: impl FnMut(u8)) -> Result<(), String> {
    let mut child = command(program)
        .arg("--gui-mode")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut errors: Vec<String> = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(rest) = line.strip_prefix("#GUI#progress ") {
                if let Ok(n) = rest.trim().trim_end_matches('%').parse::<u8>() {
                    progress(n);
                }
            } else if let Some(rest) = line.strip_prefix("#GUI#error ") {
                errors.push(rest.trim().to_string());
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    match status.code() {
        Some(0) | Some(1) => Ok(()),
        _ => Err(errors
            .into_iter()
            .next()
            .unwrap_or_else(|| "mkvtoolnix_failed".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: u32, kind: Kind, language: &str, default: bool) -> Track {
        Track {
            id,
            number: id + 1,
            kind,
            codec: "C".into(),
            language: language.into(),
            name: String::new(),
            default,
            forced: false,
            channels: 0,
        }
    }

    fn model() -> Vec<Track> {
        vec![
            track(0, Kind::Video, "und", false),
            track(1, Kind::Audio, "en", true),
            track(2, Kind::Audio, "de", false),
            track(3, Kind::Subtitles, "en", false),
            track(4, Kind::Subtitles, "de", false),
        ]
    }

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn same_order_only_edits_what_changes() {
        let tracks = model();
        let mut layout: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        assert!(!needs_remux(&tracks, &layout));
        assert!(edit_args(&tracks, &layout).is_empty());
        layout[1].default = false;
        layout[2].default = true;
        layout[4].name = "Deutsch".into();
        assert_eq!(
            strings(&edit_args(&tracks, &layout)),
            [
                "--edit",
                "track:@2",
                "--set",
                "flag-default=0",
                "--edit",
                "track:@3",
                "--set",
                "flag-default=1",
                "--edit",
                "track:@5",
                "--set",
                "name=Deutsch",
            ]
        );
    }

    #[test]
    fn moved_or_removed_tracks_need_a_new_file() {
        let tracks = model();
        let mut layout: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        layout.swap(1, 2);
        assert!(needs_remux(&tracks, &layout));
        let mut layout: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        layout[3].keep = false;
        assert!(needs_remux(&tracks, &layout));
    }

    #[test]
    fn remux_puts_tracks_in_the_new_order() {
        let tracks = model();
        let mut layout: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        layout.swap(1, 2);
        layout.swap(3, 4);
        layout[4].keep = false; // the English subtitles, now last
        let args = strings(&remux_args(
            Path::new("in.mkv"),
            Path::new("out.mkv"),
            &layout,
            &tracks,
        ));
        let order = args.iter().position(|a| a == "--track-order").unwrap();
        assert_eq!(args[order + 1], "0:0,0:2,0:1,0:4");
        let subs = args.iter().position(|a| a == "--subtitle-tracks").unwrap();
        assert_eq!(args[subs + 1], "4");
        assert!(!args.contains(&"--audio-tracks".to_string()));
        assert!(args.contains(&"2:0".to_string()) || args.contains(&"2:1".to_string()));
    }

    #[test]
    fn all_subtitles_removed() {
        let tracks = model();
        let mut layout: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        layout[3].keep = false;
        layout[4].keep = false;
        let args = strings(&remux_args(
            Path::new("in.mkv"),
            Path::new("out.mkv"),
            &layout,
            &tracks,
        ));
        assert!(args.contains(&"--no-subtitles".to_string()));
    }

    #[test]
    fn layout_must_name_every_track_once() {
        let tracks = model();
        let mut layout: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        assert!(check_layout(&tracks, &layout).is_ok());
        layout.pop();
        assert_eq!(check_layout(&tracks, &layout).unwrap_err(), "bad_layout");
        let mut layout: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        layout.iter_mut().for_each(|w| w.keep = false);
        assert_eq!(check_layout(&tracks, &layout).unwrap_err(), "nothing_kept");
    }

    #[test]
    fn files_with_other_tracks_are_not_the_same() {
        let a = model();
        let mut b = model();
        assert!(same_tracks(&a, &b));
        b[4].default = true;
        b[4].name = "x".into();
        assert!(same_tracks(&a, &b));
        b[2].language = "fr".into();
        assert!(!same_tracks(&a, &b));
        assert!(!same_tracks(&a, &a[..4]));
    }

    #[test]
    fn work_files_are_not_found() {
        assert!(is_work_file(Path::new("/x/Film.tracks-part.mkv")));
        assert!(!is_work_file(Path::new("/x/Film.mkv")));
        assert_eq!(
            work_file(Path::new("/x/Film.mkv")),
            Path::new("/x/Film.tracks-part.mkv")
        );
    }
}
