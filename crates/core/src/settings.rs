//! User settings, stored as `settings.json` in the app folder.

use crate::history::{home, Action, OnConflict};
use crate::provider::Source;
use crate::watch::Watch;
use crate::Error;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The user's own TMDb API key or read access token.
    pub tmdb_key: String,
    /// Language for titles from online sources, e.g. `de` or `en`.
    pub language: String,
    /// Interface language (`de`, `en`); empty follows the system.
    pub ui_language: String,
    pub series_source: Source,
    pub action: Action,
    pub on_conflict: OnConflict,
    /// Replace files on drives without a recycle bin too (network shares,
    /// memory sticks). The file that is replaced there is deleted for good.
    pub replace_without_trash: bool,
    /// The view that was open last (`movie`, `series`, ...); the app starts with it.
    pub last_view: String,
    /// Template per mode (`movie`, `series`, `music`, `photo`, `general`).
    pub templates: BTreeMap<String, String>,
    /// Closing the window leaves the app running beside the clock, so that
    /// the watched folders are still looked after.
    pub background: bool,
    /// Ask the release page for a newer version when the app starts.
    pub check_updates: bool,
    /// Folders whose new files are renamed without being asked for.
    pub watches: Vec<Watch>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            tmdb_key: String::new(),
            language: "de".into(),
            ui_language: String::new(),
            series_source: Source::Tvmaze,
            action: Action::Move,
            on_conflict: OnConflict::Skip,
            replace_without_trash: false,
            last_view: String::new(),
            templates: BTreeMap::new(),
            background: false,
            check_updates: false,
            watches: Vec::new(),
        }
    }
}

pub fn load() -> Settings {
    fs::read(home().join("settings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(settings: &Settings) -> Result<(), Error> {
    fs::create_dir_all(home())?;
    let json = serde_json::to_vec_pretty(settings).map_err(|e| Error::Other(e.to_string()))?;
    fs::write(home().join("settings.json"), json)?;
    Ok(())
}
