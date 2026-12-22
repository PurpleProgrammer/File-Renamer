//! Runs MKVToolNix for real. Skipped where it is not installed.

use file_renamer_core::tracks::{self, Kind, Outcome, Tools, Wanted};
use std::path::{Path, PathBuf};
use std::process::Command;

fn tools() -> Option<Tools> {
    let tools = Tools::find("");
    if tools.is_none() {
        eprintln!("MKVToolNix not installed, test skipped");
    }
    tools
}

/// A Matroska file with three subtitle tracks: en (default), de, fr.
fn sample(tools: &Tools, dir: &Path, name: &str) -> PathBuf {
    for lang in ["en", "de", "fr"] {
        std::fs::write(
            dir.join(format!("{lang}.srt")),
            format!("1\n00:00:00,000 --> 00:00:02,000\n{lang}\n"),
        )
        .unwrap();
    }
    let out = dir.join(name);
    let status = Command::new(&tools.mkvmerge)
        .arg("-q")
        .arg("-o")
        .arg(&out)
        .args(["--language", "0:en", "--default-track-flag", "0:1"])
        .arg(dir.join("en.srt"))
        .args(["--language", "0:de", "--default-track-flag", "0:0"])
        .arg(dir.join("de.srt"))
        .args(["--language", "0:fr", "--default-track-flag", "0:0"])
        .arg(dir.join("fr.srt"))
        .status()
        .unwrap();
    assert!(status.code().unwrap() <= 1);
    out
}

fn languages(tools: &Tools, path: &Path) -> Vec<String> {
    tracks::read(tools, path)
        .unwrap()
        .into_iter()
        .map(|t| t.language)
        .collect()
}

#[test]
fn reads_reorders_and_marks() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = sample(&tools, dir.path(), "a.mkv");
    let model = tracks::read(&tools, &file).unwrap();
    assert_eq!(model.len(), 3);
    assert!(model.iter().all(|t| t.kind == Kind::Subtitles));
    assert_eq!(languages(&tools, &file), ["en", "de", "fr"]);

    // Same order: only the flags change, in place.
    let mut layout: Vec<Wanted> = model.iter().map(Wanted::from_track).collect();
    layout[0].default = false;
    layout[1].default = true;
    layout[1].forced = true;
    layout[1].name = "Deutsch".into();
    let outcome = tracks::apply(&tools, &file, &model, &layout, None, false, |_| {})
        .unwrap()
        .outcome;
    assert_eq!(outcome, Outcome::Edited);
    let now = tracks::read(&tools, &file).unwrap();
    assert!(!now[0].default && now[1].default && now[1].forced);
    assert_eq!(now[1].name, "Deutsch");
    // A second time there is nothing to do.
    let outcome = tracks::apply(&tools, &file, &model, &layout, None, false, |_| {})
        .unwrap()
        .outcome;
    assert_eq!(outcome, Outcome::Unchanged);

    // German first, French removed, written into another folder.
    let out = tempfile::tempdir().unwrap();
    let layout = vec![
        layout[1].clone(),
        layout[0].clone(),
        Wanted {
            keep: false,
            ..layout[2].clone()
        },
    ];
    let outcome = tracks::apply(
        &tools,
        &file,
        &model,
        &layout,
        Some(out.path()),
        false,
        |_| {},
    )
    .unwrap()
    .outcome;
    assert_eq!(outcome, Outcome::Remuxed);
    let written = out.path().join("a.mkv");
    let now = tracks::read(&tools, &written).unwrap();
    assert_eq!(languages(&tools, &written), ["de", "en"]);
    assert!(now[0].default && now[0].forced && !now[1].default);
    assert_eq!(now[0].name, "Deutsch");
    // The original is untouched, and no work file is left.
    assert_eq!(languages(&tools, &file), ["en", "de", "fr"]);
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 1);
    // The target exists now: nothing is overwritten.
    let again = tracks::apply(
        &tools,
        &file,
        &model,
        &layout,
        Some(out.path()),
        false,
        |_| {},
    );
    assert_eq!(again.unwrap_err(), "target_exists");
}

#[test]
fn files_with_other_tracks_are_left_alone() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let model_file = sample(&tools, dir.path(), "a.mkv");
    let model = tracks::read(&tools, &model_file).unwrap();
    let other = dir.path().join("b.mkv");
    let status = Command::new(&tools.mkvmerge)
        .arg("-q")
        .arg("-o")
        .arg(&other)
        .args(["--language", "0:it"])
        .arg(dir.path().join("en.srt"))
        .status()
        .unwrap();
    assert!(status.code().unwrap() <= 1);
    let layout: Vec<Wanted> = model.iter().rev().map(Wanted::from_track).collect();
    let result = tracks::apply(&tools, &other, &model, &layout, None, false, |_| {});
    assert_eq!(result.unwrap_err(), "different_tracks");
    assert_eq!(languages(&tools, &other), ["it"]);
    let found = tracks::find(&[dir.path().to_path_buf()], false);
    assert_eq!(found.len(), 2);
}

#[test]
fn a_preset_arranges_files_with_different_tracks() {
    use file_renamer_core::track_presets::{Others, Preset, Rule};
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    // en (default), de, fr; and a second file with only fr and de.
    let full = sample(&tools, dir.path(), "a.mkv");
    let short = dir.path().join("b.mkv");
    let status = Command::new(&tools.mkvmerge)
        .arg("-q")
        .arg("-o")
        .arg(&short)
        .args(["--language", "0:fr"])
        .arg(dir.path().join("fr.srt"))
        .args(["--language", "0:ger"])
        .arg(dir.path().join("de.srt"))
        .status()
        .unwrap();
    assert!(status.code().unwrap() <= 1);
    let preset = Preset {
        name: "Deutsch".into(),
        subtitles: Rule::parse_list("de+default+forced,en").unwrap(),
        other_subtitles: Others::Drop,
        ..Preset::default()
    };
    for file in [&full, &short] {
        let outcome = tracks::apply_preset(&tools, file, &preset, None, true, |_| {})
            .unwrap()
            .outcome;
        assert_eq!(outcome, Outcome::Remuxed);
    }
    assert_eq!(languages(&tools, &full), ["de", "en"]);
    assert_eq!(languages(&tools, &short), ["de"]);
    let now = tracks::read(&tools, &full).unwrap();
    assert!(now[0].default && now[0].forced && !now[1].default);
    // Arranged already: nothing more to do.
    let again = tracks::apply_preset(&tools, &full, &preset, None, true, |_| {}).unwrap();
    assert_eq!(again.outcome, Outcome::Unchanged);
}

/// Changes in place, written anew and into another folder: the history takes
/// each of them back.
#[test]
fn track_changes_can_be_taken_back() {
    use file_renamer_core::history;
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    // History, settings and recycle bin of this test stay in its own folder.
    std::env::set_var("FILE_RENAMER_HOME", dir.path().join("home"));
    std::env::set_var("XDG_DATA_HOME", dir.path().join("data"));
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let file = sample(&tools, &work, "a.mkv");
    let model = tracks::read(&tools, &file).unwrap();

    // 1. Flags and a name, in place.
    let mut layout: Vec<Wanted> = model.iter().map(Wanted::from_track).collect();
    layout[0].default = false;
    layout[2].default = true;
    layout[2].name = "Français".into();
    let done = tracks::apply(&tools, &file, &model, &layout, None, false, |_| {}).unwrap();
    assert_eq!(done.outcome, Outcome::Edited);
    let run = history::note_tracks(None, done.change.unwrap()).unwrap();

    // 2. Same batch: another file, written into another folder.
    let second = sample(&tools, &work, "b.mkv");
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut reorder: Vec<Wanted> = model.iter().map(Wanted::from_track).collect();
    reorder.swap(0, 1);
    let done = tracks::apply(&tools, &second, &model, &reorder, Some(&out), false, |_| {}).unwrap();
    assert_eq!(done.outcome, Outcome::Remuxed);
    let same = history::note_tracks(Some(&run), done.change.unwrap()).unwrap();
    assert_eq!(same, run, "one batch, one history entry");
    assert_eq!(history::load().iter().filter(|e| e.id == run).count(), 1);

    let report = history::undo(Some(&run)).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.restored, 2);
    let back = tracks::read(&tools, &file).unwrap();
    assert!(back[0].default && !back[2].default);
    assert_eq!(back[2].name, "");
    assert!(!out.join("b.mkv").exists());

    // 3. Written anew in place: the original comes back from the recycle bin.
    let mut drop_fr: Vec<Wanted> = model.iter().map(Wanted::from_track).collect();
    drop_fr[2].keep = false;
    let done = tracks::apply(&tools, &file, &model, &drop_fr, None, false, |_| {}).unwrap();
    assert_eq!(done.outcome, Outcome::Remuxed);
    assert_eq!(languages(&tools, &file), ["en", "de"]);
    let run = history::note_tracks(None, done.change.unwrap()).unwrap();
    let report = history::undo(Some(&run)).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(languages(&tools, &file), ["en", "de", "fr"]);
}

#[test]
fn subtitle_times_are_read_as_mkvmerge_writes_them() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let srt: String = (0..150)
        .map(|n| {
            let at = |s: u32| format!("00:{:02}:{:02},250", s / 60, s % 60);
            format!("{}\n{} --> {}\nLine\n\n", n + 1, at(n * 7), at(n * 7 + 2))
        })
        .collect();
    std::fs::write(dir.path().join("a.srt"), srt).unwrap();
    // With the index, and with none, so that the file is gone through.
    for cues in ["0:all", "0:none"] {
        let out = dir.path().join("a.mkv");
        let status = Command::new(&tools.mkvmerge)
            .args(["-q", "--cues", cues, "--language", "0:de", "-o"])
            .arg(&out)
            .arg(dir.path().join("a.srt"))
            .status()
            .unwrap();
        assert!(status.success());
        let found = file_renamer_core::subtitle_times::read(&out).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].starts.len(), 150);
        assert!((found[0].starts[149] - 1043.25).abs() < 0.002);
    }
}
