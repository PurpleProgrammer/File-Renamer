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
    let outcome = tracks::apply(&tools, &file, &model, &layout, None, false, |_| {}).unwrap();
    assert_eq!(outcome, Outcome::Edited);
    let now = tracks::read(&tools, &file).unwrap();
    assert!(!now[0].default && now[1].default && now[1].forced);
    assert_eq!(now[1].name, "Deutsch");
    // A second time there is nothing to do.
    let outcome = tracks::apply(&tools, &file, &model, &layout, None, false, |_| {}).unwrap();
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
    .unwrap();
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
        let outcome = tracks::apply_preset(&tools, file, &preset, None, true, |_| {}).unwrap();
        assert_eq!(outcome, Outcome::Remuxed);
    }
    assert_eq!(languages(&tools, &full), ["de", "en"]);
    assert_eq!(languages(&tools, &short), ["de"]);
    let now = tracks::read(&tools, &full).unwrap();
    assert!(now[0].default && now[0].forced && !now[1].default);
    // Arranged already: nothing more to do.
    let again = tracks::apply_preset(&tools, &full, &preset, None, true, |_| {}).unwrap();
    assert_eq!(again, Outcome::Unchanged);
}
