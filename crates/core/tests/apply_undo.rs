//! End-to-end: preview, apply, undo. Runs in one test so the shared
//! `FILE_RENAMER_HOME` is not raced by parallel tests.

use file_renamer_core::engine::{preview, Mode, Request, Status};
use file_renamer_core::history::{apply, load, undo, Action, OnConflict};
use file_renamer_core::provider::{Http, Source};
use file_renamer_core::rules::Rule;
use file_renamer_core::Error;
use std::fs;

struct NoHttp;
impl Http for NoHttp {
    fn get(&self, _url: &str, _bearer: Option<&str>) -> Result<serde_json::Value, Error> {
        Err(Error::Http("offline".into()))
    }
}

#[test]
fn apply_and_undo_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("FILE_RENAMER_HOME", dir.path().join("home"));
    std::env::set_var("XDG_DATA_HOME", dir.path().join("data"));
    let work = dir.path().join("work");
    fs::create_dir(&work).unwrap();
    let a = work.join("a_one.txt");
    let b = work.join("b_two.txt");
    fs::write(&a, b"A").unwrap();
    fs::write(&b, b"B").unwrap();

    let mut req = Request {
        mode: Mode::General,
        files: vec![a.clone(), b.clone()],
        template: Some("{folder}/{fn}".into()),
        rules: vec![Rule::Replace {
            find: "_".into(),
            with: " ".into(),
            regex: false,
            case_sensitive: false,
        }],
        output: Some(dir.path().join("out")),
        source: Source::Tmdb,
        language: "en".into(),
        api_key: None,
        tvdb_pin: None,
        query: None,
        id: None,
        picks: Default::default(),
        trust: false,
        episodes: Default::default(),
        acoustid_key: None,
    };
    let items = preview(&req, &NoHttp).unwrap();
    assert!(items.iter().all(|i| i.status == Status::Ok));

    // Test mode changes nothing and records nothing.
    let dry = apply(&items, Action::Test, OnConflict::Skip, false);
    assert_eq!(dry.done.len(), 2);
    assert!(a.exists() && dry.history_id.is_none() && load().is_empty());

    // Move, then undo: files and folders are back as before.
    let moved = apply(&items, Action::Move, OnConflict::Skip, false);
    assert_eq!(moved.done.len(), 2);
    let target = dir.path().join("out/work/a one.txt");
    assert!(target.exists() && !a.exists());
    let report = undo(None).unwrap();
    assert_eq!(report.restored, 2);
    assert!(a.exists() && b.exists() && !dir.path().join("out").exists());
    assert!(load()[0].undone);
    assert!(undo(None).is_err());

    // Copy keeps the originals; undo removes the copies.
    let copied = apply(&items, Action::Copy, OnConflict::Skip, false);
    assert_eq!(copied.done.len(), 2);
    assert!(a.exists() && target.exists());

    // A second run meets existing targets: skip, then index.
    let again = preview(&req, &NoHttp).unwrap();
    assert!(again.iter().all(|i| i.status == Status::Conflict));
    let skipped = apply(&again, Action::Copy, OnConflict::Skip, false);
    assert_eq!((skipped.done.len(), skipped.skipped.len()), (0, 2));
    let indexed = apply(&again, Action::Copy, OnConflict::Index, false);
    assert!(dir.path().join("out/work/a one (2).txt").exists());
    assert_eq!(indexed.done.len(), 2);
    undo(indexed.history_id.as_deref()).unwrap();
    assert!(!dir.path().join("out/work/a one (2).txt").exists() && target.exists());

    // Hard links share content with the original.
    req.output = Some(dir.path().join("links"));
    let links = preview(&req, &NoHttp).unwrap();
    let linked = apply(&links, Action::Hardlink, OnConflict::Skip, false);
    assert_eq!(linked.done.len(), 2);
    assert_eq!(
        fs::read(dir.path().join("links/work/b two.txt")).unwrap(),
        b"B"
    );

    // Case-only rename works in place.
    req.output = None;
    req.template = Some("{fn|upper}".into());
    req.rules.clear();
    let upper = preview(&req, &NoHttp).unwrap();
    assert_eq!(upper[0].status, Status::Ok);
    let done = apply(&upper, Action::Move, OnConflict::Skip, false);
    assert_eq!(done.done.len(), 2);
    assert!(work.join("A_ONE.txt").exists());

    // Overwrite: the replaced file goes to the recycle bin, and the undo
    // brings it back from there.
    let older = dir.path().join("out/work/a one.txt");
    fs::write(&older, b"older").unwrap();
    req.output = Some(dir.path().join("out"));
    req.template = Some("{folder}/{fn}".into());
    req.rules = vec![Rule::Replace {
        find: "_".into(),
        with: " ".into(),
        regex: false,
        case_sensitive: false,
    }];
    let a = work.join("A_ONE.txt");
    req.files = vec![a.clone()];
    req.rules.push(Rule::Case {
        mode: file_renamer_core::rules::CaseMode::Lower,
    });
    let replace = preview(&req, &NoHttp).unwrap();
    assert_eq!(replace[0].status, Status::Conflict);
    let replaced = apply(&replace, Action::Move, OnConflict::Overwrite, false);
    assert!(replaced.done[0].replaced, "{:?}", replaced);
    assert_ne!(fs::read(&older).unwrap(), b"older");
    let report = undo(replaced.history_id.as_deref()).unwrap();
    assert!(
        report.failed.is_empty() && report.in_trash.is_empty(),
        "{:?}",
        report
    );
    assert_eq!(fs::read(&older).unwrap(), b"older");
    assert!(a.exists());
}
