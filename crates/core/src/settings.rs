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
    /// The API key for TheTVDB and the PIN of the user's subscription there.
    pub tvdb_key: String,
    pub tvdb_pin: String,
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
    /// Offer test versions (pre-releases on GitHub) as updates too.
    pub beta_updates: bool,
    /// Folders whose new files are renamed without being asked for.
    pub watches: Vec<Watch>,
    /// The key of the user's own application at AcoustID.org, for recognising
    /// music without tags by its sound.
    pub acoustid_key: String,
    /// The key of the user's own API consumer at OpenSubtitles.com.
    pub opensubtitles_key: String,
    /// Login at OpenSubtitles.com, for the account's full daily allowance.
    pub opensubtitles_user: String,
    pub opensubtitles_password: String,
    /// Subtitle languages in order of preference, e.g. `de,en`. Empty: the
    /// language for titles.
    pub subtitle_languages: String,
    /// The folder MKVToolNix is installed in, for changing the tracks of MKV
    /// files. Empty: looked for on the PATH and where its installer puts it.
    pub mkvtoolnix_path: String,
    /// Saved arrangements of tracks by language, for many MKV files at once.
    pub track_presets: Vec<crate::track_presets::Preset>,
    /// The introduction at the first start was shown (finished or skipped).
    pub welcomed: bool,
}

impl Settings {
    /// The key for an online source, if it needs one and it is set.
    pub fn source_key(&self, source: Source) -> Option<String> {
        let key = match source {
            Source::Tmdb => &self.tmdb_key,
            Source::Tvdb => &self.tvdb_key,
            Source::Tvmaze => return None,
        };
        Some(key.clone()).filter(|k| !k.is_empty())
    }

    pub fn subscriber_pin(&self) -> Option<String> {
        Some(self.tvdb_pin.clone()).filter(|p| !p.is_empty())
    }

    /// The subtitle languages that are wanted, the most wanted first.
    pub fn wanted_subtitles(&self) -> Vec<String> {
        let list = crate::subtitles::languages(&self.subtitle_languages);
        if list.is_empty() {
            crate::subtitles::languages(self.language.split('-').next().unwrap_or(""))
        } else {
            list
        }
    }

    pub fn subtitle_account(&self) -> crate::subtitles::Account {
        crate::subtitles::Account {
            key: self.opensubtitles_key.trim().to_string(),
            user: self.opensubtitles_user.trim().to_string(),
            password: self.opensubtitles_password.clone(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            tmdb_key: String::new(),
            tvdb_key: String::new(),
            tvdb_pin: String::new(),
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
            beta_updates: false,
            watches: Vec::new(),
            acoustid_key: String::new(),
            opensubtitles_key: String::new(),
            opensubtitles_user: String::new(),
            opensubtitles_password: String::new(),
            subtitle_languages: String::new(),
            mkvtoolnix_path: String::new(),
            welcomed: false,
            track_presets: Vec::new(),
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
