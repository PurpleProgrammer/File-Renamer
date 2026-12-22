//! Builds the preview: for every file, the name it would get.

use crate::media::{self, AUDIO_EXT, PHOTO_EXT, SUBTITLE_EXT, VIDEO_EXT};
use crate::music;
use crate::parse::{
    normalize, parse_name, parse_series_name, similarity, tidy_title, title_within, ParsedName,
};
use crate::provider::{fit, Episode, Http, Lookup, Movie, Series, Source};
use crate::rules::{self, Rule};
use crate::template::{Template, Value, Values};
use crate::video;
use crate::Error;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Movie,
    Series,
    Music,
    Photo,
    General,
}

impl Mode {
    pub fn default_template(self) -> &'static str {
        match self {
            Mode::Movie => "{n}[ ({y})]",
            Mode::Series => "{n} - {S00E00}[ - {t}]",
            Mode::Music => "[{track:02} ]{artist} - {title}",
            Mode::Photo => "{date:%Y-%m-%d %H.%M.%S}",
            Mode::General => "{fn}",
        }
    }

    pub fn extensions(self) -> Option<Vec<&'static str>> {
        match self {
            Mode::Movie | Mode::Series => Some([VIDEO_EXT, SUBTITLE_EXT].concat()),
            Mode::Music => Some(AUDIO_EXT.to_vec()),
            Mode::Photo => Some(PHOTO_EXT.to_vec()),
            Mode::General => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub mode: Mode,
    pub files: Vec<PathBuf>,
    /// Empty or missing: the mode's default template.
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// Target folder; missing means each file stays in its own folder.
    #[serde(default)]
    pub output: Option<PathBuf>,
    #[serde(default)]
    pub source: Source,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub api_key: Option<String>,
    /// The PIN of a subscription at TheTVDB.
    #[serde(default)]
    pub tvdb_pin: Option<String>,
    /// Overrides the title read from the file names (movies and series).
    #[serde(default)]
    pub query: Option<String>,
    /// The film or series with this id at the source, for all files.
    #[serde(default)]
    pub id: Option<u64>,
    /// Matches chosen by hand, by the key of their [`Group`].
    #[serde(default)]
    pub picks: HashMap<String, Pick>,
    /// Rename uncertain matches without having them confirmed.
    #[serde(default)]
    pub trust: bool,
    /// Episodes assigned by hand, by file. A subtitle takes the one of its video.
    #[serde(default)]
    pub episodes: HashMap<PathBuf, EpisodePick>,
    /// The key for AcoustID. With one, music without title or artist in its
    /// tags is recognised by its sound.
    #[serde(default)]
    pub acoustid_key: Option<String>,
}

/// The episode the user assigned to a file, whatever its name says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodePick {
    pub season: u32,
    pub number: u32,
}

/// The episodes a file was matched to: `number` to `last` of one season.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeRef {
    /// The series at the source.
    pub series: u64,
    pub season: u32,
    pub number: u32,
    pub last: u32,
}

/// What the user decided for a group of files.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    /// The film or series to take. Also confirms an uncertain match.
    #[serde(default)]
    pub id: Option<u64>,
    /// Search for this title instead of the one read from the names.
    #[serde(default)]
    pub query: Option<String>,
}

fn default_language() -> String {
    "en".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Unchanged,
    Conflict,
    NoMatch,
    /// Several films or series fit about equally well. The new name is the
    /// best guess; it is not applied until the match is confirmed.
    Unsure,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub source: PathBuf,
    pub target: Option<PathBuf>,
    pub status: Status,
    /// Machine-readable reason, e.g. `target_exists` or `missing_values:album`.
    pub detail: String,
    /// What the file was matched to, e.g. "Dune (2021)".
    pub matched: String,
    /// Key of the [`Group`] the file belongs to; empty without online lookup.
    #[serde(default)]
    pub group: String,
    /// For a subtitle: the video beside it that it belongs to. It is renamed
    /// only together with that video.
    #[serde(default)]
    pub follows: Option<PathBuf>,
    /// For a file of a series: the episodes it was matched to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<EpisodeRef>,
}

/// A film or series that a group of files may be.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub id: u64,
    pub title: String,
    pub year: Option<i32>,
    /// The original title or another name, where it differs from the title.
    pub other: String,
    /// Where a series comes from, e.g. "BBC One, GB".
    pub note: String,
}

/// Files that share a title and therefore a match: all episodes of "Dark" with
/// their subtitles. A choice is made once for the whole group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    /// Stays the same when another match is picked, so a pick finds its group.
    pub key: String,
    /// The title that was searched for.
    pub title: String,
    /// What the source found, best first.
    pub choices: Vec<Choice>,
    pub chosen: Option<u64>,
    /// Another choice fits about as well as the chosen one.
    pub unsure: bool,
    /// Series only: episodes that were broadcast but are not among the files,
    /// in the seasons the files belong to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<Episode>,
}

/// The preview with the matches it rests on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub items: Vec<Item>,
    pub groups: Vec<Group>,
}

/// How many results a group lists.
const CHOICES: usize = 10;
/// A result this close to the best one is a rival: the match is uncertain.
/// The margin leaves "Breaking Band" out for "Breaking Bad".
const RIVAL_MARGIN: f64 = 0.05;
/// A namesake needs at least a tenth of the ratings at TMDb to be a rival ...
const RIVAL_VOTES: u64 = 10;
/// ... or a weight at TVmaze that is at most this much lower.
const RIVAL_WEIGHT: u64 = 10;

/// Whether a namesake is known well enough to be meant instead of the best match.
fn known_as_well(source: Source, other: u64, best: u64) -> bool {
    match source {
        Source::Tmdb => other * RIVAL_VOTES >= best,
        Source::Tvmaze => other + RIVAL_WEIGHT >= best,
        // Its search does not say how well known a series is.
        Source::Tvdb => true,
    }
}

static SUB_LANG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\.(german|deutsch|english|englisch|french|italian|spanish|[a-z]{2,3})((?:\.(?:forced|sdh|cc))?)$",
    )
    .unwrap()
});

/// The part of a subtitle name that says language and kind, as it is kept:
/// ".de", ".en.forced". Language names become their code.
fn subtitle_suffix(stem: &str) -> Option<(usize, String)> {
    let c = SUB_LANG.captures(stem)?;
    let language = c[1].to_lowercase();
    let code = match language.as_str() {
        "german" | "deutsch" => "de",
        "english" | "englisch" => "en",
        "french" => "fr",
        "italian" => "it",
        "spanish" => "es",
        other => other,
    };
    Some((c.get(0)?.start(), format!(".{code}{}", c[2].to_lowercase())))
}

/// Folders that only group files: "Season 2", "Staffel 02", "S02".
static SEASON_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:season|staffel|series|s)[ ._-]*(\d{1,2})$").unwrap());
/// Folders that say nothing about the title.
static PLAIN_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:specials?|extras?|featurettes?|subs?|subtitles?|untertitel|sample|cd[ ._-]*\d+|dis[ck][ ._-]*\d+)$",
    )
    .unwrap()
});
/// File names that say nothing about the title: "movie", "Episode 2", "title00".
static PLAIN_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:movie|film|video|feature|main|episode|folge|title|track)[ ._-]*\d{0,3}$")
        .unwrap()
});

/// Lists the files below the given paths. Folders are filtered by the mode's file types;
/// files named directly are always kept.
pub fn expand_paths(paths: &[PathBuf], recursive: bool, mode: Mode) -> Vec<PathBuf> {
    let wanted = mode.extensions();
    let mut out = BTreeSet::new();
    for path in paths {
        if path.is_file() {
            out.insert(path.clone());
        } else if path.is_dir() {
            let depth = if recursive { usize::MAX } else { 1 };
            for entry in walkdir::WalkDir::new(path)
                .max_depth(depth)
                .into_iter()
                .filter_entry(|e| {
                    e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.')
                })
                .flatten()
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let ext = media::extension(entry.path());
                if wanted.as_ref().is_none_or(|w| w.contains(&ext.as_str())) {
                    out.insert(entry.into_path());
                }
            }
        }
    }
    out.into_iter().collect()
}

struct Work {
    values: Values,
    parsed: ParsedName,
    /// Text kept between name and extension, e.g. ".en" for subtitles.
    suffix: String,
    matched: String,
    problem: Option<String>,
    /// Key of the group; empty without online lookup.
    group: String,
    /// The match chosen by hand.
    pin: Option<u64>,
    episode: Option<EpisodeRef>,
}

pub fn preview(req: &Request, http: &dyn Http) -> Result<Vec<Item>, Error> {
    plan(req, http).map(|plan| plan.items)
}

/// The preview together with the matches the user can choose from.
pub fn plan(req: &Request, http: &dyn Http) -> Result<Plan, Error> {
    let template_src = req
        .template
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(req.mode.default_template());
    let template = Template::parse(template_src)?;
    rules::validate(&req.rules)?;

    let mut works: Vec<Work> = req
        .files
        .iter()
        .enumerate()
        .map(|(i, path)| base_work(path, i, req))
        .collect();

    let mut groups = Vec::new();
    match req.mode {
        Mode::Movie => groups = lookup_movies(req, http, &mut works),
        Mode::Series => groups = lookup_series(req, http, &mut works),
        Mode::Music => {
            let key = req.acoustid_key.as_deref().filter(|k| !k.trim().is_empty());
            for (work, path) in works.iter_mut().zip(&req.files) {
                match media::music_values(path, &mut work.values) {
                    Ok(()) => work.matched = "tags".into(),
                    Err(e) if e == "no_tags" => work.problem = Some(e),
                    Err(_) => work.problem = Some("unreadable".into()),
                }
                let named = work.values.contains_key("title") && work.values.contains_key("artist");
                if let Some(key) = key.filter(|_| !named) {
                    recognise_music(work, path, key, http);
                }
            }
        }
        Mode::Photo => {
            for (work, path) in works.iter_mut().zip(&req.files) {
                match media::photo_values(path, &mut work.values) {
                    Ok(()) => {
                        if let Some(Value::Text(src)) = work.values.get("datesource") {
                            work.matched = src.clone();
                        }
                    }
                    Err(e) => work.problem = Some(e),
                }
            }
        }
        Mode::General => {}
    }
    if template.uses(video::KEYS) {
        video_values(&mut works, &req.files);
    }

    let mut items: Vec<Item> = Vec::with_capacity(works.len());
    for (i, (work, path)) in works.iter().zip(&req.files).enumerate() {
        let mut item = Item {
            source: path.clone(),
            target: None,
            status: Status::NoMatch,
            detail: String::new(),
            matched: work.matched.clone(),
            group: work.group.clone(),
            follows: None,
            episode: work.episode,
        };
        if let Some(problem) = &work.problem {
            item.detail = problem.clone();
            items.push(item);
            continue;
        }
        let rendered = template.render(&work.values);
        if !rendered.missing.is_empty() {
            item.detail = format!("missing_values:{}", rendered.missing.join(","));
            items.push(item);
            continue;
        }
        let mut parts: Vec<String> = rendered.text.split('/').map(String::from).collect();
        if let Some(last) = parts.last_mut() {
            let renamed = rules::apply(&req.rules, last, i);
            *last = crate::template::clean_path(&crate::template::sanitize_value(&renamed));
        }
        if parts.last().is_none_or(|p| p.is_empty()) {
            item.detail = "empty_name".into();
            items.push(item);
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let file = parts.pop().unwrap();
        let file = if ext.is_empty() {
            format!("{file}{}", work.suffix)
        } else {
            format!("{file}{}.{ext}", work.suffix)
        };
        let mut target = req
            .output
            .clone()
            .unwrap_or_else(|| path.parent().map(Path::to_path_buf).unwrap_or_default());
        for part in parts {
            target.push(part);
        }
        target.push(file);
        item.status = if &target == path {
            Status::Unchanged
        } else {
            Status::Ok
        };
        item.target = Some(target);
        items.push(item);
    }

    mark_conflicts(&mut items);
    if matches!(req.mode, Mode::Movie | Mode::Series) {
        follow_videos(&mut items, &works);
    }
    if !req.trust {
        let unsure: HashSet<&str> = groups
            .iter()
            .filter(|g| g.unsure)
            .map(|g| g.key.as_str())
            .collect();
        for item in items.iter_mut() {
            if item.status == Status::Ok && unsure.contains(item.group.as_str()) {
                item.status = Status::Unsure;
                item.detail = "unsure".into();
            }
        }
    }
    Ok(Plan { items, groups })
}

fn base_work(path: &Path, index: usize, req: &Request) -> Work {
    let mut stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let ext = media::extension(path);
    let mut suffix = String::new();
    if matches!(req.mode, Mode::Movie | Mode::Series) && SUBTITLE_EXT.contains(&ext.as_str()) {
        if let Some((start, kept)) = subtitle_suffix(&stem) {
            suffix = kept;
            stem.truncate(start);
        }
    }
    let mut values = Values::new();
    values.insert("fn".into(), Value::text(stem.clone()));
    values.insert("ext".into(), Value::text(ext));
    values.insert("i".into(), Value::Num(index as i64 + 1));
    if let Some(folder) = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|f| f.to_str())
    {
        values.insert("folder".into(), Value::text(folder));
    }
    if let Some(m) = media::modified(path) {
        values.insert("modified".into(), Value::Date(m));
    }
    let mut parsed = if req.mode == Mode::Series {
        parse_series_name(&stem)
    } else {
        parse_name(&stem)
    };
    if matches!(req.mode, Mode::Movie | Mode::Series) {
        fill_from_folders(path, &mut parsed);
    }
    if parsed.title.is_empty() {
        parsed.title = tidy_title(&stem);
    }
    if req.mode == Mode::Series {
        if let Some(pick) = episode_pick(req, path, &stem) {
            parsed.season = Some(pick.season);
            parsed.episode = Some(pick.number);
            parsed.episode_end = None;
            parsed.number = None;
            parsed.airdate = None;
        }
    }
    if let Some(q) = req
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        parsed.title = q.to_string();
        parsed.year = None;
    }
    let mut group = String::new();
    let mut pin = None;
    if matches!(req.mode, Mode::Movie | Mode::Series) {
        // The key comes from the names alone, before any pick changes the title.
        group = match parsed.year {
            Some(y) => format!("{}|{y}", normalize(&parsed.title)),
            None => normalize(&parsed.title),
        };
        pin = req.id;
        if let Some(pick) = req.picks.get(&group) {
            if let Some(q) = pick
                .query
                .as_deref()
                .map(str::trim)
                .filter(|q| !q.is_empty())
            {
                parsed.title = q.to_string();
                parsed.year = None;
            }
            pin = pick.id.or(pin);
        }
    }
    Work {
        values,
        parsed,
        suffix,
        matched: String::new(),
        problem: None,
        group,
        pin,
        episode: None,
    }
}

/// The episode assigned by hand to this file or, for a subtitle, to the video
/// beside it. `stem` is the name without extension and subtitle language.
fn episode_pick(req: &Request, path: &Path, stem: &str) -> Option<EpisodePick> {
    if let Some(pick) = req.episodes.get(path) {
        return Some(*pick);
    }
    if !SUBTITLE_EXT.contains(&media::extension(path).as_str()) {
        return None;
    }
    req.episodes
        .iter()
        .find(|(video, _)| {
            video.parent() == path.parent()
                && !SUBTITLE_EXT.contains(&media::extension(video).as_str())
                && video
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(stem))
        })
        .map(|(_, pick)| *pick)
}

/// Fills in what the tags of a music file leave out, from what the file sounds
/// like. Tags that are there stay as they are.
fn recognise_music(work: &mut Work, path: &Path, key: &str, http: &dyn Http) {
    // A file that cannot be listened to keeps the problem it has.
    let Ok(sound) = music::sound(path) else {
        return;
    };
    let asked = std::time::Instant::now();
    let found = music::recognise(http, key, &sound);
    if asked.elapsed() > std::time::Duration::from_millis(20) {
        // AcoustID allows three requests a second. An answer this fast was remembered.
        std::thread::sleep(std::time::Duration::from_millis(350));
    }
    match found {
        Ok(Some(song)) => {
            let mut put = |name: &str, text: Option<String>| {
                if let Some(text) = text {
                    work.values
                        .entry(name.to_string())
                        .or_insert(Value::Text(text));
                }
            };
            put("title", Some(song.title));
            put("artist", Some(song.artist.clone()));
            put("albumartist", Some(song.artist));
            put("album", song.album);
            work.matched = "sound".into();
            work.problem = None;
        }
        Ok(None) => {
            if work.problem.is_some() {
                work.problem = Some("not_recognised".into());
            }
        }
        Err(e) => work.problem = Some(e.to_string()),
    }
}

/// Every episode of a series in order, for choosing one by hand.
pub fn episode_list(
    source: Source,
    language: &str,
    api_key: Option<String>,
    tvdb_pin: Option<String>,
    series: u64,
    http: &dyn Http,
) -> Result<Vec<Episode>, Error> {
    let lookup = Lookup {
        http,
        source,
        api_key,
        tvdb_pin,
        language: language.to_string(),
    };
    let mut episodes = lookup.all_episodes(series)?;
    episodes.sort_by_key(|e| (e.season, e.number));
    Ok(episodes)
}

/// Whether an episode was broadcast by `today` (`YYYY-MM-DD`). One without a date was not.
fn aired(episode: &Episode, today: &str) -> bool {
    episode
        .airdate
        .as_deref()
        .is_some_and(|date| !date.is_empty() && date <= today)
}

/// The episodes that the files of a series leave out: those of the seasons
/// the files belong to that were broadcast. Specials are not counted.
fn missing_episodes(episodes: &[Episode], have: &[EpisodeRef], today: &str) -> Vec<Episode> {
    let held = |season: u32, number: u32| {
        have.iter()
            .any(|e| e.season == season && (e.number..=e.last).contains(&number))
    };
    let mut missing: Vec<Episode> = episodes
        .iter()
        .filter(|e| e.season > 0 && have.iter().any(|h| h.season == e.season))
        .filter(|e| !held(e.season, e.number) && aired(e, today))
        .cloned()
        .collect();
    missing.sort_by_key(|e| (e.season, e.number));
    missing.dedup_by_key(|e| (e.season, e.number));
    missing
}

/// Takes what the file name lacks from the folders above it: the title for
/// "Inception (2010)/movie.mkv", the season for "Dark/Season 2/E05.mkv" and the
/// year for "Heat (1995)/Heat.mkv".
fn fill_from_folders(path: &Path, parsed: &mut ParsedName) {
    let needs_title = parsed.title.is_empty() || PLAIN_NAME.is_match(&parsed.title);
    let mut season = None;
    for dir in path.ancestors().skip(1).take(3) {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            break;
        };
        if let Some(c) = SEASON_DIR.captures(name) {
            season = season.or(c[1].parse().ok());
            continue;
        }
        if PLAIN_DIR.is_match(name) {
            continue;
        }
        let folder = parse_name(name);
        if folder.title.is_empty() {
            break;
        }
        if folder.episode.is_none() {
            season = season.or(folder.season);
        }
        if needs_title {
            parsed.title = folder.title;
            parsed.year = parsed.year.or(folder.year);
        } else if parsed.year.is_none() && similarity(&folder.title, &parsed.title) >= 0.8 {
            parsed.year = folder.year;
        }
        break;
    }
    if parsed.episode.is_some() && parsed.season.is_none() {
        parsed.season = season.or(Some(1));
    }
}

/// A film fits when its title resembles the one in the file name. With the same
/// year, a title that contains the other is enough: "Amelie (2001)" is
/// "Die fabelhafte Welt der Amélie", "Leon The Professional (1994)" is "Léon".
fn movie_fits(movie: &Movie, parsed: &ParsedName) -> bool {
    let title = &parsed.title;
    if similarity(&movie.title, title).max(similarity(&movie.original_title, title)) >= 0.5 {
        return true;
    }
    parsed.year.is_some()
        && parsed.year == movie.year
        && (title_within(&movie.title, title) || title_within(&movie.original_title, title))
}

fn error_code(e: &Error) -> String {
    match e {
        Error::MissingApiKey => "missing_api_key".into(),
        Error::Http(code) if code.starts_with("offline") => "offline".into(),
        Error::Http(code) => code.clone(),
        Error::Unsupported(code) => code.clone(),
        other => other.to_string(),
    }
}

fn lookup<'a>(req: &Request, http: &'a dyn Http) -> Lookup<'a> {
    Lookup {
        http,
        source: req.source,
        api_key: req.api_key.clone(),
        tvdb_pin: req.tvdb_pin.clone(),
        language: req.language.clone(),
    }
}

fn movie_score(movie: &Movie, parsed: &ParsedName) -> f64 {
    let title = &parsed.title;
    let likeness = similarity(&movie.title, title).max(similarity(&movie.original_title, title));
    fit(likeness, parsed.year, movie.year)
}

/// What was found for the films of one title.
struct MovieGroup {
    title: String,
    list: Vec<Movie>,
    chosen: Result<Option<Movie>, String>,
    unsure: bool,
}

fn find_movie(lookup: &Lookup, parsed: &ParsedName, pin: Option<u64>) -> MovieGroup {
    let title = parsed.title.clone();
    let searched = lookup
        .search_movie(&parsed.title, parsed.year)
        .map_err(|e| error_code(&e));
    let Some(id) = pin else {
        return match searched {
            Err(code) => MovieGroup {
                title,
                list: Vec::new(),
                chosen: Err(code),
                unsure: false,
            },
            Ok(list) => {
                let mut fitting = list.iter().filter(|m| movie_fits(m, parsed));
                let chosen = fitting.next().cloned();
                // "Dune" without a year is the film of 1984 as well as that of 2021.
                let unsure = chosen.as_ref().is_some_and(|best| {
                    fitting.any(|m| {
                        movie_score(m, parsed) + RIVAL_MARGIN >= movie_score(best, parsed)
                            && known_as_well(lookup.source, m.votes, best.votes)
                    })
                });
                MovieGroup {
                    title,
                    list,
                    chosen: Ok(chosen),
                    unsure,
                }
            }
        };
    };
    // The search only fills the list here; the chosen film is taken either way.
    let mut list = searched.unwrap_or_default();
    let chosen = match list.iter().find(|m| m.id == id).cloned() {
        Some(movie) => Ok(Some(movie)),
        None => lookup
            .movie(id)
            .map(|movie| {
                list.insert(0, movie.clone());
                Some(movie)
            })
            .map_err(|e| error_code(&e)),
    };
    MovieGroup {
        title,
        list,
        chosen,
        unsure: false,
    }
}

fn lookup_movies(req: &Request, http: &dyn Http, works: &mut [Work]) -> Vec<Group> {
    let lookup = lookup(req, http);
    let mut order: Vec<String> = Vec::new();
    let mut cache: HashMap<String, MovieGroup> = HashMap::new();
    for work in works.iter_mut() {
        let found = cache.entry(work.group.clone()).or_insert_with(|| {
            order.push(work.group.clone());
            find_movie(&lookup, &work.parsed, work.pin)
        });
        match &found.chosen {
            Ok(Some(movie)) => {
                work.values
                    .insert("n".into(), Value::text(movie.title.clone()));
                work.values
                    .insert("original".into(), Value::text(movie.original_title.clone()));
                work.values.insert("id".into(), Value::Num(movie.id as i64));
                work.matched = movie.title.clone();
                if let Some(y) = movie.year {
                    work.values.insert("y".into(), Value::Num(y as i64));
                    work.matched = format!("{} ({y})", movie.title);
                }
            }
            Ok(None) => work.problem = Some("no_match".into()),
            Err(code) => work.problem = Some(code.clone()),
        }
    }
    order
        .into_iter()
        .filter_map(|key| {
            let found = cache.remove(&key)?;
            Some(Group {
                key,
                title: found.title,
                choices: found
                    .list
                    .iter()
                    .take(CHOICES)
                    .map(|m| Choice {
                        id: m.id,
                        title: m.title.clone(),
                        year: m.year,
                        other: Some(&m.original_title)
                            .filter(|o| **o != m.title)
                            .cloned()
                            .unwrap_or_default(),
                        note: String::new(),
                    })
                    .collect(),
                chosen: found.chosen.ok().flatten().map(|m| m.id),
                unsure: found.unsure,
                missing: Vec::new(),
            })
        })
        .collect()
}

/// A series that may be meant, with its episodes once they were needed.
struct Candidate {
    series: Series,
    episodes: Option<Result<Vec<Episode>, String>>,
}

/// Series of the same name beyond the best match that are tried as well.
const NAMESAKES: usize = 2;
/// A further series counts as a namesake only when its name fits this well.
const NAMESAKE_LIKENESS: f64 = 0.8;

/// Season and episode for a name without marker, read against the episode list.
/// A day of broadcast is looked up as such. A bare number is, in this order:
/// the one episode with that number (a single season, or numbers that run
/// through all seasons), the nth episode of the series ("One Piece - 1071"),
/// or season and episode written together ("Game of Thrones - 301").
fn find_unmarked(parsed: &ParsedName, episodes: &[Episode]) -> Option<(u32, u32)> {
    let mut regular: Vec<&Episode> = episodes.iter().filter(|e| e.season > 0).collect();
    regular.sort_by_key(|e| (e.season, e.number));
    if let Some(day) = &parsed.airdate {
        return regular
            .iter()
            .find(|e| e.airdate.as_deref() == Some(day.as_str()))
            .map(|e| (e.season, e.number));
    }
    let n = parsed.number?;
    let mut same = regular.iter().filter(|e| e.number == n);
    if let (Some(only), None) = (same.next(), same.next()) {
        return Some((only.season, only.number));
    }
    if let Some(nth) = regular.get(n as usize - 1) {
        return Some((nth.season, nth.number));
    }
    regular
        .iter()
        .find(|e| n >= 100 && e.season == n / 100 && e.number == n % 100)
        .map(|e| (e.season, e.number))
}

/// The episodes a file holds, if the series has them: season, first and last
/// number, and the episodes themselves.
fn find_episodes(
    parsed: &ParsedName,
    episodes: &[Episode],
) -> Option<(u32, u32, u32, Vec<Episode>)> {
    let (season, number) = parsed
        .season
        .zip(parsed.episode)
        .or_else(|| find_unmarked(parsed, episodes))?;
    let last = parsed
        .episode_end
        .filter(|end| *end > number)
        .unwrap_or(number);
    let hits: Vec<Episode> = (number..=last)
        .filter_map(|n| {
            episodes
                .iter()
                .find(|e| e.season == season && e.number == n)
                .cloned()
        })
        .collect();
    (!hits.is_empty()).then_some((season, number, last, hits))
}

/// What was found for the files of one series title.
struct SeriesGroup {
    title: String,
    list: Vec<Series>,
    candidates: Result<Vec<Candidate>, String>,
    /// The series the first file was matched to.
    chosen: Option<u64>,
    unsure: bool,
}

fn find_series(lookup: &Lookup, parsed: &ParsedName, pin: Option<u64>) -> SeriesGroup {
    let title = parsed.title.clone();
    let searched = lookup
        .search_series(&parsed.title, parsed.year)
        .map_err(|e| error_code(&e));
    let candidate = |series: Series| Candidate {
        series,
        episodes: None,
    };
    let Some(id) = pin else {
        let found = match searched {
            Ok(found) => found,
            Err(code) => {
                return SeriesGroup {
                    title,
                    list: Vec::new(),
                    candidates: Err(code),
                    chosen: None,
                    unsure: false,
                }
            }
        };
        // The best match, and series of the same name in case it lacks the
        // episode: "One Piece" is a short new series and a very long old one.
        let mut list: Vec<Series> = Vec::new();
        for series in &found {
            let likeness = series.likeness(&parsed.title);
            let fits = if list.is_empty() {
                likeness >= 0.5
            } else {
                likeness >= NAMESAKE_LIKENESS
            };
            if !fits {
                break;
            }
            list.push(series.clone());
            if list.len() > NAMESAKES {
                break;
            }
        }
        let score = |s: &Series| fit(s.likeness(&parsed.title), parsed.year, s.year);
        // With a year in the name, "Doctor Who (2005)" has no rival in the one of 1963.
        let unsure = list.split_first().is_some_and(|(best, rest)| {
            rest.iter().any(|s| {
                score(s) + RIVAL_MARGIN >= score(best)
                    && known_as_well(lookup.source, s.renown, best.renown)
            })
        });
        return SeriesGroup {
            title,
            list: found,
            candidates: Ok(list.into_iter().map(candidate).collect()),
            chosen: None,
            unsure,
        };
    };
    // The search only fills the list here; the chosen series is taken either way.
    let mut list = searched.unwrap_or_default();
    let chosen = match list.iter().find(|s| s.id == id).cloned() {
        Some(series) => Ok(series),
        None => lookup
            .series(id)
            .inspect(|series| list.insert(0, series.clone()))
            .map_err(|e| error_code(&e)),
    };
    SeriesGroup {
        title,
        list,
        candidates: chosen.map(|series| vec![candidate(series)]),
        chosen: Some(id),
        unsure: false,
    }
}

fn lookup_series(req: &Request, http: &dyn Http, works: &mut [Work]) -> Vec<Group> {
    let lookup = lookup(req, http);
    // Seasons needed per series, so TMDb is asked once per season.
    // The year belongs to the key: "Doctor Who (1963)" and "Doctor Who (2005)" differ.
    let mut seasons: HashMap<String, BTreeSet<u32>> = HashMap::new();
    // Series with a file that names no season need every episode.
    let mut whole: BTreeSet<String> = BTreeSet::new();
    for work in works.iter() {
        let key = work.group.clone();
        if work.parsed.number.is_some() || work.parsed.airdate.is_some() {
            whole.insert(key);
        } else if let Some(s) = work.parsed.season {
            seasons.entry(key).or_default().insert(s);
        }
    }
    let mut order: Vec<String> = Vec::new();
    let mut cache: HashMap<String, SeriesGroup> = HashMap::new();
    for work in works.iter_mut() {
        let parsed = work.parsed.clone();
        let key = work.group.clone();
        // Looked up even for a file without episode, so the group can be listed.
        let group = cache.entry(key.clone()).or_insert_with(|| {
            order.push(key.clone());
            find_series(&lookup, &parsed, work.pin)
        });
        let marked = parsed.season.zip(parsed.episode);
        if marked.is_none() && parsed.number.is_none() && parsed.airdate.is_none() {
            work.problem = Some("no_episode_number".into());
            continue;
        }
        let candidates = match &mut group.candidates {
            Ok(list) if list.is_empty() => {
                work.problem = Some("no_match".into());
                continue;
            }
            Ok(list) => list,
            Err(code) => {
                work.problem = Some(code.clone());
                continue;
            }
        };
        let mut found = None;
        let mut failure = None;
        for candidate in candidates.iter_mut() {
            let id = candidate.series.id;
            let episodes = candidate.episodes.get_or_insert_with(|| {
                if whole.contains(&key) {
                    lookup.all_episodes(id)
                } else {
                    let wanted: Vec<u32> = seasons
                        .get(&key)
                        .map(|s| s.iter().copied().collect())
                        .unwrap_or_default();
                    lookup.episodes(id, &wanted)
                }
                .map_err(|e| error_code(&e))
            });
            match episodes {
                Ok(episodes) => {
                    if let Some(hit) = find_episodes(&parsed, episodes) {
                        found = Some((candidate.series.clone(), hit));
                        break;
                    }
                }
                Err(code) => {
                    failure = Some(code.clone());
                    break;
                }
            }
        }
        let Some((series, (season, number, last, hits))) = found else {
            // TVmaze lists specials within their season, without a number.
            let unnumbered = req.source == Source::Tvmaze && parsed.season == Some(0);
            let code = if unnumbered {
                "specials_need_tmdb"
            } else {
                "no_episode"
            };
            work.problem = Some(failure.unwrap_or_else(|| code.into()));
            work.matched = candidates[0].series.name.clone();
            continue;
        };
        group.chosen.get_or_insert(series.id);
        let v = &mut work.values;
        v.insert("n".into(), Value::text(series.name.clone()));
        if let Some(y) = series.year {
            v.insert("y".into(), Value::Num(y as i64));
        }
        v.insert("id".into(), Value::Num(series.id as i64));
        v.insert("s".into(), Value::Num(season as i64));
        v.insert("e".into(), Value::Num(number as i64));
        let (code, cross) = if last > number {
            (
                format!("S{season:02}E{number:02}-E{last:02}"),
                format!("{season}x{number:02}-{last:02}"),
            )
        } else {
            (
                format!("S{season:02}E{number:02}"),
                format!("{season}x{number:02}"),
            )
        };
        // The placeholder is written the way the result should look.
        v.insert("S00E00".into(), Value::text(code.clone()));
        v.insert("s00e00".into(), Value::text(code.to_lowercase()));
        v.insert("sxe".into(), Value::text(cross));
        let titles: Vec<&str> = hits
            .iter()
            .map(|e| e.title.as_str())
            .filter(|t| !t.is_empty())
            .collect();
        if !titles.is_empty() {
            v.insert("t".into(), Value::text(titles.join(" & ")));
        }
        if let Some(air) = hits[0].airdate.as_deref().filter(|a| !a.is_empty()) {
            v.insert("airdate".into(), Value::text(air));
        }
        work.matched = format!("{} {code}", series.name);
        work.episode = Some(EpisodeRef {
            series: series.id,
            season,
            number,
            last,
        });
    }
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    order
        .into_iter()
        .filter_map(|key| {
            let found = cache.remove(&key)?;
            let candidates = found.candidates.ok().unwrap_or_default();
            let first = candidates.first().map(|c| c.series.id);
            let chosen = found.chosen.or(first);
            let have: Vec<EpisodeRef> = works
                .iter()
                .filter(|w| w.group == key)
                .filter_map(|w| w.episode)
                .filter(|e| Some(e.series) == chosen)
                .collect();
            let missing = candidates
                .iter()
                .find(|c| Some(c.series.id) == chosen)
                .and_then(|c| c.episodes.as_ref()?.as_ref().ok())
                .map(|episodes| missing_episodes(episodes, &have, &today))
                .unwrap_or_default();
            Some(Group {
                key,
                title: found.title,
                choices: found
                    .list
                    .iter()
                    .take(CHOICES)
                    .map(|s| Choice {
                        id: s.id,
                        title: s.name.clone(),
                        year: s.year,
                        other: s
                            .aka
                            .as_ref()
                            .filter(|a| **a != s.name)
                            .cloned()
                            .unwrap_or_default(),
                        note: s.note.clone(),
                    })
                    .collect(),
                chosen,
                unsure: found.unsure,
                missing,
            })
        })
        .collect()
}

/// What the video files say about themselves, for the templates that ask.
/// A subtitle gets the values of the video it belongs to, so that the two
/// keep the same name.
fn video_values(works: &mut [Work], files: &[PathBuf]) {
    let ext_in = |path: &Path, list: &[&str]| list.contains(&media::extension(path).as_str());
    // The videos of each folder by their name without extension.
    let mut folders: HashMap<PathBuf, HashMap<String, PathBuf>> = HashMap::new();
    for (work, path) in works.iter_mut().zip(files) {
        let Some(Value::Text(stem)) = work.values.get("fn").cloned() else {
            continue;
        };
        let video = if ext_in(path, VIDEO_EXT) {
            Some(path.clone())
        } else if ext_in(path, SUBTITLE_EXT) {
            let folder = path.parent().unwrap_or(Path::new("")).to_path_buf();
            folders
                .entry(folder.clone())
                .or_insert_with(|| {
                    std::fs::read_dir(&folder)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|p| ext_in(p, VIDEO_EXT))
                        .filter_map(|p| {
                            let stem = p.file_stem()?.to_str()?.to_lowercase();
                            Some((stem, p))
                        })
                        .collect()
                })
                .get(&stem.to_lowercase())
                .cloned()
        } else {
            continue;
        };
        let info = video.as_deref().and_then(video::read);
        video::fill(info.as_ref(), &stem, &mut work.values);
    }
}

/// Ties each subtitle to the video of the same name in its folder. Where the
/// video's new name is taken, the subtitle is held back with it.
fn follow_videos(items: &mut [Item], works: &[Work]) {
    let is_subtitle = |path: &Path| SUBTITLE_EXT.contains(&media::extension(path).as_str());
    // "fn" is the name without extension, for subtitles also without language.
    let name_of = |item: &Item, work: &Work| match work.values.get("fn") {
        Some(Value::Text(stem)) => item.source.with_file_name(stem.to_lowercase()),
        _ => item.source.clone(),
    };
    let videos: HashMap<PathBuf, usize> = items
        .iter()
        .zip(works)
        .enumerate()
        .filter(|(_, (item, _))| !is_subtitle(&item.source))
        .map(|(i, (item, work))| (name_of(item, work), i))
        .collect();
    for i in 0..items.len() {
        if !is_subtitle(&items[i].source) {
            continue;
        }
        let Some(&video) = videos.get(&name_of(&items[i], &works[i])) else {
            continue;
        };
        items[i].follows = Some(items[video].source.clone());
        if items[video].status == Status::Conflict && items[i].status == Status::Ok {
            items[i].status = Status::Conflict;
            items[i].detail = "video_conflict".into();
        }
    }
}

fn key_of(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Flags targets that are used twice or already exist on disk.
fn mark_conflicts(items: &mut [Item]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in items.iter() {
        if let (Some(t), Status::Ok | Status::Unchanged) = (&item.target, item.status) {
            *counts.entry(key_of(t)).or_default() += 1;
        }
    }
    for item in items.iter_mut() {
        if item.status != Status::Ok {
            continue;
        }
        let Some(target) = &item.target else { continue };
        if counts.get(&key_of(target)).copied().unwrap_or(0) > 1 {
            item.status = Status::Conflict;
            item.detail = "duplicate_target".into();
        } else if key_of(target) != key_of(&item.source) && target.exists() {
            item.status = Status::Conflict;
            item.detail = "target_exists".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testing::FakeHttp;
    use serde_json::json;
    use std::fs;

    fn request(mode: Mode, files: Vec<PathBuf>) -> Request {
        Request {
            mode,
            files,
            template: None,
            rules: vec![],
            output: None,
            source: Source::Tmdb,
            language: "de".into(),
            api_key: Some("key".into()),
            tvdb_pin: None,
            query: None,
            id: None,
            picks: HashMap::new(),
            trust: false,
            episodes: HashMap::new(),
            acoustid_key: None,
        }
    }

    fn touch(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, b"x").unwrap();
        p
    }

    #[test]
    fn movies_get_title_and_year_and_subtitles_keep_language() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "dune.2021.1080p.web.mkv");
        let b = touch(dir.path(), "dune.2021.1080p.web.de.srt");
        let http = FakeHttp::new(vec![(
            "/search/movie",
            json!({"results": [{"id": 2, "title": "Dune", "original_title": "Dune", "release_date": "2021-09-15"}]}),
        )]);
        let items = preview(&request(Mode::Movie, vec![a, b]), &http).unwrap();
        assert_eq!(
            items[0].target.as_ref().unwrap().file_name().unwrap(),
            "Dune (2021).mkv"
        );
        assert_eq!(
            items[1].target.as_ref().unwrap().file_name().unwrap(),
            "Dune (2021).de.srt"
        );
        assert_eq!(items[0].status, Status::Ok);
        // Both files share one search.
        assert_eq!(http.calls.lock().unwrap().len(), 1);
    }

    fn dark() -> FakeHttp {
        FakeHttp::new(vec![
            (
                "/search/shows",
                json!([{"show": {"id": 7, "name": "Dark", "premiered": "2017-12-01"}}]),
            ),
            (
                "/shows/7/episodes",
                json!([
                    {"season": 1, "number": 1, "name": "Geheimnisse", "airdate": "2017-12-01"},
                    {"season": 1, "number": 2, "name": "Lügen", "airdate": "2017-12-01"},
                    {"season": 1, "number": 3, "name": "Gestern und Heute", "airdate": "2017-12-01"},
                    {"season": 1, "number": 4, "name": "Noch nicht gesendet", "airdate": "2999-01-01"},
                    {"season": 1, "number": 5, "name": "Ohne Datum", "airdate": ""},
                    {"season": 2, "number": 1, "name": "Anfänge und Enden", "airdate": "2019-06-21"},
                    {"season": 0, "number": 1, "name": "Making of", "airdate": "2018-01-01"}
                ]),
            ),
        ])
    }

    #[test]
    fn an_episode_assigned_by_hand_beats_the_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let wrong = touch(dir.path(), "Dark.S01E09.mkv");
        let unnumbered = touch(dir.path(), "Dark.mkv");
        let subtitle = touch(dir.path(), "Dark.de.srt");
        let mut req = request(
            Mode::Series,
            vec![wrong.clone(), unnumbered.clone(), subtitle],
        );
        req.source = Source::Tvmaze;
        let plan = plan(&req, &dark()).unwrap();
        assert_eq!(plan.items[0].detail, "no_episode");
        assert_eq!(plan.items[1].detail, "no_episode_number");
        assert_eq!(plan.items[0].episode, None);

        req.episodes.insert(
            wrong,
            EpisodePick {
                season: 1,
                number: 2,
            },
        );
        req.episodes.insert(
            unnumbered,
            EpisodePick {
                season: 2,
                number: 1,
            },
        );
        let plan = super::plan(&req, &dark()).unwrap();
        let name = |i: usize| {
            let target = plan.items[i].target.as_ref().unwrap();
            target.file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!(name(0), "Dark - S01E02 - Lügen.mkv");
        assert_eq!(name(1), "Dark - S02E01 - Anfänge und Enden.mkv");
        // The subtitle has no pick of its own; it takes the one of its video.
        assert_eq!(name(2), "Dark - S02E01 - Anfänge und Enden.de.srt");
        assert_eq!(
            plan.items[0].episode,
            Some(EpisodeRef {
                series: 7,
                season: 1,
                number: 2,
                last: 2
            })
        );
    }

    #[test]
    fn a_group_names_the_broadcast_episodes_that_are_not_among_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let files = vec![
            touch(dir.path(), "Dark.S01E01.mkv"),
            touch(dir.path(), "Dark.S01E03.mkv"),
            touch(dir.path(), "Dark.S01E03.de.srt"),
        ];
        let mut req = request(Mode::Series, files);
        req.source = Source::Tvmaze;
        let plan = plan(&req, &dark()).unwrap();
        // Not the one still to come, the one without a date, the special or the other season.
        let missing: Vec<(u32, u32)> = plan.groups[0]
            .missing
            .iter()
            .map(|e| (e.season, e.number))
            .collect();
        assert_eq!(missing, vec![(1, 2)]);

        let all = episode_list(Source::Tvmaze, "de", None, None, 7, &dark()).unwrap();
        assert_eq!(all.len(), 7);
        assert_eq!((all[0].season, all[0].number), (0, 1));
    }

    #[test]
    fn a_file_with_two_episodes_covers_both() {
        let have = [EpisodeRef {
            series: 7,
            season: 1,
            number: 1,
            last: 2,
        }];
        let episode = |number: u32| Episode {
            season: 1,
            number,
            title: String::new(),
            airdate: Some("2020-01-01".into()),
        };
        let missing = missing_episodes(&[episode(1), episode(2), episode(3)], &have, "2024-01-01");
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].number, 3);
        assert!(missing_episodes(&[episode(3)], &have, "2019-12-31").is_empty());
    }

    #[test]
    fn series_episodes_with_folder_template() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Dark.S01E02.720p.mkv");
        let b = touch(dir.path(), "Dark.S01E09.720p.mkv");
        let c = touch(dir.path(), "Dark.Trailer.mkv");
        let http = FakeHttp::new(vec![
            (
                "/search/shows",
                json!([{"show": {"id": 7, "name": "Dark", "premiered": "2017-12-01"}}]),
            ),
            (
                "/shows/7/episodes",
                json!([{"season": 1, "number": 2, "name": "Lügen", "airdate": "2017-12-01"}]),
            ),
        ]);
        let mut req = request(Mode::Series, vec![a, b, c]);
        req.source = Source::Tvmaze;
        req.template = Some("{n}/Staffel {s:02}/{n} - {S00E00} - {t}".into());
        req.output = Some(dir.path().join("out"));
        let items = preview(&req, &http).unwrap();
        assert_eq!(
            items[0].target.as_ref().unwrap(),
            &dir.path()
                .join("out/Dark/Staffel 01/Dark - S01E02 - Lügen.mkv")
        );
        assert_eq!(
            (items[1].status, items[1].detail.as_str()),
            (Status::NoMatch, "no_episode")
        );
        assert_eq!(items[2].detail, "no_episode_number");
    }

    #[test]
    fn missing_api_key_is_reported_per_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Heat.1995.mkv");
        let http = FakeHttp::new(vec![]);
        let mut req = request(Mode::Movie, vec![a]);
        req.api_key = None;
        let items = preview(&req, &http).unwrap();
        assert_eq!(items[0].detail, "missing_api_key");
    }

    #[test]
    fn music_without_tags_is_recognised_by_its_sound() {
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("track07.wav");
        crate::music::tests::tune(&song, 20);
        let http = FakeHttp::new(vec![(
            "api.acoustid.org",
            json!({ "results": [{ "score": 0.95, "recordings": [{
                "title": "Heroes", "artists": [{ "name": "David Bowie" }],
                "releasegroups": [{ "title": "Heroes", "type": "Album" }]
            }]}]}),
        )]);
        let mut req = request(Mode::Music, vec![song.clone()]);
        req.template = Some("{artist}/{album}/{artist} - {title}".into());

        // Without a key nothing is asked, and the file says why it has no name.
        let items = preview(&req, &http).unwrap();
        assert_eq!(items[0].detail, "no_tags");
        assert!(http.calls.lock().unwrap().is_empty());

        req.acoustid_key = Some("key".into());
        let items = preview(&req, &http).unwrap();
        assert_eq!(items[0].status, Status::Ok, "{}", items[0].detail);
        assert_eq!(items[0].matched, "sound");
        let target = items[0].target.clone().unwrap();
        assert!(target.ends_with("David Bowie/Heroes/David Bowie - Heroes.wav"));

        // A sound nobody knows leaves the file alone.
        let unknown = FakeHttp::new(vec![("api.acoustid.org", json!({ "results": [] }))]);
        let items = preview(&req, &unknown).unwrap();
        assert_eq!(items[0].detail, "not_recognised");
    }

    #[test]
    fn general_rules_and_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "IMG_001.txt");
        let b = touch(dir.path(), "img_002.txt");
        let c = touch(dir.path(), "keep.txt");
        touch(dir.path(), "Scan 2.txt");
        let http = FakeHttp::new(vec![]);
        let mut req = request(Mode::General, vec![a, b, c]);
        req.rules = vec![Rule::Replace {
            find: r"^img_0*".into(),
            with: "Scan ".into(),
            regex: true,
            case_sensitive: false,
        }];
        let items = preview(&req, &http).unwrap();
        assert_eq!(items[0].status, Status::Ok);
        assert_eq!(
            items[0].target.as_ref().unwrap().file_name().unwrap(),
            "Scan 1.txt"
        );
        assert_eq!(
            (items[1].status, items[1].detail.as_str()),
            (Status::Conflict, "target_exists")
        );
        assert_eq!(items[2].status, Status::Unchanged);

        req.rules = vec![Rule::Replace {
            find: r".*".into(),
            with: "same".into(),
            regex: true,
            case_sensitive: false,
        }];
        let items = preview(&req, &http).unwrap();
        assert!(items.iter().all(|i| i.detail == "duplicate_target"));
    }

    #[test]
    fn music_without_tags_and_photo_fallback_date() {
        let dir = tempfile::tempdir().unwrap();
        let song = touch(dir.path(), "song.mp3");
        let photo = touch(dir.path(), "photo.jpg");
        let http = FakeHttp::new(vec![]);
        let items = preview(&request(Mode::Music, vec![song]), &http).unwrap();
        assert_eq!(items[0].status, Status::NoMatch);
        let items = preview(&request(Mode::Photo, vec![photo]), &http).unwrap();
        assert_eq!(items[0].status, Status::Ok);
        assert_eq!(items[0].matched, "file");
    }

    #[test]
    fn expand_filters_folders_by_mode() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "a.mkv");
        touch(dir.path(), "b.txt");
        fs::create_dir(dir.path().join("sub")).unwrap();
        touch(&dir.path().join("sub"), "c.mp4");
        let flat = expand_paths(&[dir.path().to_path_buf()], false, Mode::Movie);
        assert_eq!(flat.len(), 1);
        let deep = expand_paths(&[dir.path().to_path_buf()], true, Mode::Movie);
        assert_eq!(deep.len(), 2);
        let all = expand_paths(&[dir.path().to_path_buf()], true, Mode::General);
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn two_series_with_one_name_are_told_apart_by_year() {
        let dir = tempfile::tempdir().unwrap();
        let old = touch(dir.path(), "Doctor Who (1963) S01E01.avi");
        let new = touch(dir.path(), "Doctor.Who.2005.S04E10.Midnight.mkv");
        let http = FakeHttp::new(vec![
            (
                "/search/shows",
                json!([
                    {"show": {"id": 1, "name": "Doctor Who", "premiered": "1963-11-23"}},
                    {"show": {"id": 2, "name": "Doctor Who", "premiered": "2005-03-26"}}
                ]),
            ),
            (
                "/shows/1/episodes",
                json!([
                    {"season": 1, "number": 1, "name": "An Unearthly Child"},
                    {"season": 4, "number": 10, "name": "The Power of the Daleks"}
                ]),
            ),
            (
                "/shows/2/episodes",
                json!([{"season": 4, "number": 10, "name": "Midnight"}]),
            ),
        ]);
        let mut req = request(Mode::Series, vec![old, new]);
        req.source = Source::Tvmaze;
        let items = preview(&req, &http).unwrap();
        let names: Vec<_> = items
            .iter()
            .map(|i| {
                i.target
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
            })
            .collect();
        assert_eq!(
            names,
            [
                "Doctor Who - S01E01 - An Unearthly Child.avi",
                "Doctor Who - S04E10 - Midnight.mkv"
            ]
        );
    }

    #[test]
    fn title_and_season_come_from_the_folders_when_the_name_has_none() {
        let dir = tempfile::tempdir().unwrap();
        let season = dir.path().join("Chernobyl").join("Season 02");
        fs::create_dir_all(&season).unwrap();
        let a = touch(&season, "E02.mkv");
        let http = FakeHttp::new(vec![
            (
                "/search/shows?q=Chernobyl",
                json!([{"show": {"id": 5, "name": "Chernobyl", "premiered": "2019-05-06"}}]),
            ),
            (
                "/search/shows",
                json!([{"show": {"id": 6, "name": "Ситуация 202", "premiered": "2006-01-01"}}]),
            ),
            (
                "/shows/5/episodes",
                json!([
                    {"season": 1, "number": 2, "name": "Please Remain Calm"},
                    {"season": 2, "number": 2, "name": "Second Season"}
                ]),
            ),
            (
                "/shows/6/episodes",
                json!([{"season": 1, "number": 2, "name": "Серия 2"}]),
            ),
        ]);
        let mut req = request(Mode::Series, vec![a]);
        req.source = Source::Tvmaze;
        let items = preview(&req, &http).unwrap();
        assert_eq!(
            items[0].target.as_ref().unwrap().file_name().unwrap(),
            "Chernobyl - S02E02 - Second Season.mkv"
        );
    }

    #[test]
    fn a_title_in_another_script_does_not_match_a_bare_episode_number() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "E02.mkv");
        let http = FakeHttp::new(vec![(
            "/search/shows",
            json!([{"show": {"id": 6, "name": "Ситуация 202", "premiered": "2006-01-01"}}]),
        )]);
        let mut req = request(Mode::Series, vec![a]);
        req.source = Source::Tvmaze;
        req.query = Some("E02".into());
        let items = preview(&req, &http).unwrap();
        assert_eq!(
            (items[0].status, items[0].detail.as_str()),
            (Status::NoMatch, "no_match")
        );
    }

    #[test]
    fn movie_title_and_year_come_from_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let inception = dir.path().join("Inception (2010)");
        let heat = dir.path().join("Heat (1995)");
        fs::create_dir_all(&inception).unwrap();
        fs::create_dir_all(&heat).unwrap();
        let a = touch(&inception, "movie.mkv");
        let b = touch(&heat, "Heat.mkv");
        let http = FakeHttp::new(vec![
            (
                "query=Inception&year=2010",
                json!({"results": [{"id": 1, "title": "Inception", "original_title": "Inception", "release_date": "2010-07-15"}]}),
            ),
            (
                "query=Heat&year=1995",
                json!({"results": [{"id": 2, "title": "Heat", "original_title": "Heat", "release_date": "1995-12-15"}]}),
            ),
            (
                "/search/movie",
                json!({"results": [{"id": 3, "title": "Street Fighter II - The Animated Movie", "original_title": "ストリートファイターII MOVIE", "release_date": "1994-08-06"}]}),
            ),
        ]);
        let items = preview(&request(Mode::Movie, vec![b, a]), &http).unwrap();
        assert_eq!(
            items[0].target.as_ref().unwrap().file_name().unwrap(),
            "Heat (1995).mkv"
        );
        assert_eq!(
            items[1].target.as_ref().unwrap().file_name().unwrap(),
            "Inception (2010).mkv"
        );
    }

    #[test]
    fn with_the_same_year_a_contained_title_is_enough() {
        let dir = tempfile::tempdir().unwrap();
        let amelie = touch(dir.path(), "Amelie.2001.mkv");
        let leon = touch(dir.path(), "Leon.The.Professional.1994.mkv");
        let other = touch(dir.path(), "Amelie.mkv");
        let http = FakeHttp::new(vec![
            (
                "query=Leon",
                json!({"results": [{"id": 1, "title": "Léon - Der Profi", "original_title": "Léon", "release_date": "1994-09-14"}]}),
            ),
            (
                "query=Amelie",
                json!({"results": [
                    {"id": 2, "title": "Die fabelhafte Welt der Amélie", "original_title": "Le Fabuleux Destin d'Amélie Poulain", "release_date": "2001-04-25"},
                    {"id": 3, "title": "Inside the Making of Amélie", "original_title": "Inside the Making of Amélie", "release_date": "2001-11-01"}
                ]}),
            ),
        ]);
        let items = preview(&request(Mode::Movie, vec![amelie, leon, other]), &http).unwrap();
        assert_eq!(
            items[0].target.as_ref().unwrap().file_name().unwrap(),
            "Die fabelhafte Welt der Amélie (2001).mkv"
        );
        assert_eq!(
            items[1].target.as_ref().unwrap().file_name().unwrap(),
            "Léon - Der Profi (1994).mkv"
        );
        // Without a year in the name, a contained title is too little.
        assert_eq!(items[2].detail, "no_match");
    }

    #[test]
    fn season_and_episode_code_in_upper_or_lower_case() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Friends.S01E01-E02.mkv");
        let http = FakeHttp::new(vec![
            (
                "/search/shows",
                json!([{"show": {"id": 3, "name": "Friends", "premiered": "1994-09-22"}}]),
            ),
            (
                "/shows/3/episodes",
                json!([
                    {"season": 1, "number": 1, "name": "One"},
                    {"season": 1, "number": 2, "name": "Two"}
                ]),
            ),
        ]);
        let mut req = request(Mode::Series, vec![a]);
        req.source = Source::Tvmaze;
        let name = |req: &Request| {
            let items = preview(req, &http).unwrap();
            let target = items[0].target.clone().unwrap();
            target.file_name().unwrap().to_str().unwrap().to_string()
        };
        // The default keeps the usual upper case.
        assert_eq!(name(&req), "Friends - S01E01-E02 - One & Two.mkv");
        req.template = Some("{n} - {s00e00}".into());
        assert_eq!(name(&req), "Friends - s01e01-e02.mkv");
        req.template = Some("{n} - {S00E00}".into());
        assert_eq!(name(&req), "Friends - S01E01-E02.mkv");
    }

    #[test]
    fn bare_numbers_and_dates_are_read_against_the_episode_list() {
        let dir = tempfile::tempdir().unwrap();
        let got = touch(dir.path(), "Game of Thrones - 301 - Valar Dohaerys.mkv");
        let piece = touch(dir.path(), "One Piece - 5 [1080p].mkv");
        let frieren = touch(dir.path(), "[Subs] Frieren - 02 (1080p) [ABCD1234].mkv");
        let daily = touch(dir.path(), "The.Daily.Show.2024.03.15.Guest.720p.mkv");
        let gone = touch(dir.path(), "Frieren - 99.mkv");
        let episode = |s: u32, n: u32, name: &str| json!({"season": s, "number": n, "name": name, "airdate": format!("2024-03-{:02}", 10 + n)});
        let http = FakeHttp::new(vec![
            (
                "q=Game",
                json!([{"show": {"id": 1, "name": "Game of Thrones"}}]),
            ),
            ("q=One", json!([{"show": {"id": 2, "name": "One Piece"}}])),
            ("q=Frieren", json!([{"show": {"id": 3, "name": "Frieren"}}])),
            (
                "q=The",
                json!([{"show": {"id": 4, "name": "The Daily Show"}}]),
            ),
            // Three seasons of two episodes: 301 can only mean season 3, episode 1.
            (
                "/shows/1/episodes",
                json!([
                    episode(1, 1, "a"),
                    episode(1, 2, "b"),
                    episode(2, 1, "c"),
                    episode(2, 2, "d"),
                    episode(3, 1, "Valar Dohaerys"),
                    episode(3, 2, "f")
                ]),
            ),
            // Numbers start again each season: 5 is the fifth episode overall.
            (
                "/shows/2/episodes",
                json!([
                    episode(1, 1, "a"),
                    episode(1, 2, "b"),
                    episode(1, 3, "c"),
                    episode(2, 1, "d"),
                    episode(2, 2, "Fifth"),
                    episode(2, 3, "f")
                ]),
            ),
            (
                "/shows/3/episodes",
                json!([episode(1, 1, "a"), episode(1, 2, "Second")]),
            ),
            (
                "/shows/4/episodes",
                json!([episode(29, 4, "d"), episode(29, 5, "Guest")]),
            ),
        ]);
        let mut req = request(Mode::Series, vec![got, piece, frieren, daily, gone]);
        req.source = Source::Tvmaze;
        let items = preview(&req, &http).unwrap();
        let name = |i: usize| {
            let target = items[i].target.as_ref().unwrap();
            target.file_name().unwrap().to_str().unwrap().to_string()
        };
        assert_eq!(name(0), "Game of Thrones - S03E01 - Valar Dohaerys.mkv");
        assert_eq!(name(1), "One Piece - S02E02 - Fifth.mkv");
        assert_eq!(name(2), "Frieren - S01E02 - Second.mkv");
        assert_eq!(name(3), "The Daily Show - S29E05 - Guest.mkv");
        assert_eq!(items[4].detail, "no_episode");
    }

    #[test]
    fn tmdb_is_asked_for_every_season_when_the_name_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Show - 3.mkv");
        let http = FakeHttp::new(vec![
            (
                "/search/tv",
                json!({"results": [{"id": 7, "name": "Show"}]}),
            ),
            (
                "/tv/7/season/1",
                json!({"episodes": [{"episode_number": 1, "name": "a"}, {"episode_number": 2, "name": "b"}]}),
            ),
            (
                "/tv/7/season/2",
                json!({"episodes": [{"episode_number": 1, "name": "Third"}]}),
            ),
            (
                "/tv/7?",
                json!({"seasons": [{"season_number": 0}, {"season_number": 1}, {"season_number": 2}]}),
            ),
        ]);
        let items = preview(&request(Mode::Series, vec![a]), &http).unwrap();
        assert_eq!(
            items[0].target.as_ref().unwrap().file_name().unwrap(),
            "Show - S02E01 - Third.mkv"
        );
    }

    #[test]
    fn subtitles_keep_language_and_kind() {
        assert_eq!(subtitle_suffix("Dark.S01E03.de"), Some((11, ".de".into())));
        assert_eq!(
            subtitle_suffix("Dark.S01E03.German.forced"),
            Some((11, ".de.forced".into()))
        );
        assert_eq!(
            subtitle_suffix("Dark.S01E03.ENG.SDH"),
            Some((11, ".eng.sdh".into()))
        );
        assert_eq!(subtitle_suffix("Dark S01E03"), None);
    }

    #[test]
    fn a_series_is_found_by_its_other_name() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Haus des Geldes S01E01.mkv");
        let b = touch(dir.path(), "Sousou no Frieren - S01E02.mkv");
        let http = FakeHttp::new(vec![
            (
                "q=Haus",
                json!([{"show": {"id": 1, "name": "La Casa de Papel"}}]),
            ),
            (
                "q=Sousou",
                json!([
                    {"show": {"id": 2, "name": "Sousou no Frieren: ●● no Mahou"}},
                    {"show": {"id": 3, "name": "Frieren: Beyond Journey's End"}}
                ]),
            ),
            (
                "/shows/1/akas",
                json!([{"name": "Money Heist"}, {"name": "Haus des Geldes"}]),
            ),
            (
                "/shows/2/akas",
                json!([{"name": "葬送のフリーレン ～●●の魔法～"}]),
            ),
            ("/shows/3/akas", json!([{"name": "Sousou no Frieren"}])),
            (
                "/shows/1/episodes",
                json!([{"season": 1, "number": 1, "name": "Efectuar lo acordado"}]),
            ),
            (
                "/shows/2/episodes",
                json!([{"season": 1, "number": 2, "name": "Mini"}]),
            ),
            (
                "/shows/3/episodes",
                json!([{"season": 1, "number": 2, "name": "It Didn't Have to Be Magic..."}]),
            ),
        ]);
        let mut req = request(Mode::Series, vec![a, b]);
        req.source = Source::Tvmaze;
        let items = preview(&req, &http).unwrap();
        assert_eq!(
            items[0].target.as_ref().unwrap().file_name().unwrap(),
            "La Casa de Papel - S01E01 - Efectuar lo acordado.mkv"
        );
        assert_eq!(
            items[1].target.as_ref().unwrap().file_name().unwrap(),
            "Frieren - Beyond Journey's End - S01E02 - It Didn't Have to Be Magic.mkv"
        );
    }

    #[test]
    fn of_two_series_with_one_name_the_one_with_the_episode_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "One Piece - S02E01.mkv");
        let b = touch(dir.path(), "One Piece - S01E01.mkv");
        let http = FakeHttp::new(vec![
            (
                "/search/shows",
                json!([
                    {"show": {"id": 1, "name": "One Piece", "premiered": "2023-08-31"}},
                    {"show": {"id": 2, "name": "One Piece", "premiered": "1999-10-20"}},
                    {"show": {"id": 3, "name": "The One Piece", "premiered": "2027-02-04"}}
                ]),
            ),
            (
                "/shows/1/episodes",
                json!([{"season": 1, "number": 1, "name": "Romance Dawn"}]),
            ),
            (
                "/shows/2/episodes",
                json!([
                    {"season": 1, "number": 1, "name": "I'm Luffy!"},
                    {"season": 2, "number": 1, "name": "Old Series"}
                ]),
            ),
        ]);
        let mut req = request(Mode::Series, vec![a, b]);
        req.source = Source::Tvmaze;
        let items = preview(&req, &http).unwrap();
        assert_eq!(
            items[0].target.as_ref().unwrap().file_name().unwrap(),
            "One Piece - S02E01 - Old Series.mkv"
        );
        // The best match keeps the episodes it has.
        assert_eq!(
            items[1].target.as_ref().unwrap().file_name().unwrap(),
            "One Piece - S01E01 - Romance Dawn.mkv"
        );
    }

    fn dune_twice() -> FakeHttp {
        FakeHttp::new(vec![
            (
                "/search/movie",
                json!({"results": [
                    {"id": 2, "title": "Dune", "original_title": "Dune", "release_date": "2021-09-15", "vote_count": 12000},
                    {"id": 1, "title": "Der Wüstenplanet", "original_title": "Dune", "release_date": "1984-12-14", "vote_count": 3000},
                    {"id": 3, "title": "Dune", "original_title": "Dune", "release_date": "2014-01-01", "vote_count": 12}
                ]}),
            ),
            (
                "/movie/7",
                json!({"id": 7, "title": "Jodorowsky's Dune", "original_title": "Jodorowsky's Dune", "release_date": "2013-08-30"}),
            ),
        ])
    }

    fn file_name(item: &Item) -> String {
        let target = item.target.as_ref().unwrap();
        target.file_name().unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn a_film_with_a_well_known_namesake_waits_for_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Dune.mkv");
        let b = touch(dir.path(), "Dune.de.srt");
        let mut req = request(Mode::Movie, vec![a, b]);
        let found = plan(&req, &dune_twice()).unwrap();
        // The best guess is shown but held back, for the film and its subtitle.
        assert!(found.items.iter().all(|i| i.status == Status::Unsure));
        assert_eq!(file_name(&found.items[0]), "Dune (2021).mkv");
        assert_eq!(found.groups.len(), 1);
        let group = &found.groups[0];
        assert!(group.unsure);
        assert_eq!(group.chosen, Some(2));
        assert_eq!(found.items[0].group, group.key);
        let ids: Vec<u64> = group.choices.iter().map(|c| c.id).collect();
        assert_eq!(ids, [2, 1, 3]);
        assert_eq!(group.choices[1].other, "Dune");
        assert_eq!(group.choices[0].other, "");

        // Picking the same film confirms it.
        let key = group.key.clone();
        req.picks.insert(
            key.clone(),
            Pick {
                id: Some(2),
                query: None,
            },
        );
        let found = plan(&req, &dune_twice()).unwrap();
        assert!(found.items.iter().all(|i| i.status == Status::Ok));
        assert!(!found.groups[0].unsure);
        assert_eq!(found.groups[0].key, key);

        // Picking the other one renames to it.
        req.picks.get_mut(&key).unwrap().id = Some(1);
        let found = plan(&req, &dune_twice()).unwrap();
        assert_eq!(file_name(&found.items[0]), "Der Wüstenplanet (1984).mkv");
        assert_eq!(file_name(&found.items[1]), "Der Wüstenplanet (1984).de.srt");
        assert_eq!(found.groups[0].chosen, Some(1));

        // Without a pick, uncertain matches can be taken as they are.
        req.picks.clear();
        req.trust = true;
        let found = plan(&req, &dune_twice()).unwrap();
        assert!(found.items.iter().all(|i| i.status == Status::Ok));
        assert!(found.groups[0].unsure);
    }

    #[test]
    fn a_year_or_a_little_known_namesake_leaves_no_doubt() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Dune.2021.mkv");
        let found = plan(&request(Mode::Movie, vec![a]), &dune_twice()).unwrap();
        assert_eq!(found.items[0].status, Status::Ok);

        let b = touch(dir.path(), "Heat.mkv");
        let http = FakeHttp::new(vec![(
            "/search/movie",
            json!({"results": [
                {"id": 1, "title": "Heat", "original_title": "Heat", "release_date": "1995-12-15", "vote_count": 7000},
                {"id": 2, "title": "Heat", "original_title": "Heat", "release_date": "1986-11-12", "vote_count": 300}
            ]}),
        )]);
        let found = plan(&request(Mode::Movie, vec![b]), &http).unwrap();
        assert_eq!(found.items[0].status, Status::Ok);
        assert_eq!(file_name(&found.items[0]), "Heat (1995).mkv");
    }

    #[test]
    fn a_film_can_be_chosen_by_id_or_searched_by_another_title() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Dune.mkv");
        // An id that the search did not return is fetched and listed first.
        let mut req = request(Mode::Movie, vec![a.clone()]);
        req.id = Some(7);
        let found = plan(&req, &dune_twice()).unwrap();
        assert_eq!(found.items[0].status, Status::Ok);
        assert_eq!(file_name(&found.items[0]), "Jodorowsky's Dune (2013).mkv");
        assert_eq!(found.groups[0].choices[0].id, 7);
        assert_eq!(found.groups[0].choices.len(), 4);

        // An id the source does not know is reported.
        req.id = Some(8);
        let found = plan(&req, &dune_twice()).unwrap();
        assert_eq!(found.items[0].status, Status::NoMatch);
        assert_eq!(found.items[0].detail, "not_found");

        // Another title for one group; the key of the group stays.
        let http = FakeHttp::new(vec![
            (
                "query=Arrival",
                json!({"results": [{"id": 5, "title": "Arrival", "original_title": "Arrival", "release_date": "2016-11-10"}]}),
            ),
            ("/search/movie", json!({"results": []})),
        ]);
        let mut req = request(Mode::Movie, vec![a]);
        let found = plan(&req, &http).unwrap();
        assert_eq!(found.items[0].detail, "no_match");
        let key = found.groups[0].key.clone();
        req.picks.insert(
            key.clone(),
            Pick {
                id: None,
                query: Some("Arrival".into()),
            },
        );
        let found = plan(&req, &http).unwrap();
        assert_eq!(file_name(&found.items[0]), "Arrival (2016).mkv");
        assert_eq!(found.groups[0].key, key);
        assert_eq!(found.groups[0].title, "Arrival");
    }

    #[test]
    fn series_of_one_name_wait_for_confirmation_and_can_be_picked() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "Doctor.Who.S01E01.mkv");
        let b = touch(dir.path(), "Doctor.Who.S01E02.mkv");
        let c = touch(dir.path(), "Dark.S01E01.mkv");
        let http = FakeHttp::new(vec![
            (
                "/search/shows?q=Doctor",
                json!([
                    {"show": {"id": 1, "name": "Doctor Who", "premiered": "2005-03-26", "weight": 100,
                        "network": {"name": "BBC One", "country": {"code": "GB"}}}},
                    {"show": {"id": 2, "name": "Doctor Who", "premiered": "1963-11-23", "weight": 99,
                        "network": null, "webChannel": {"name": "BritBox", "country": null}}},
                    {"show": {"id": 3, "name": "Doctor Who", "premiered": "1996-05-12", "weight": 40}}
                ]),
            ),
            (
                "/search/shows?q=Dark",
                json!([
                    {"show": {"id": 9, "name": "Dark", "premiered": "2017-12-01", "weight": 99}},
                    {"show": {"id": 8, "name": "Dark", "premiered": "2005-01-01", "weight": 20}}
                ]),
            ),
            (
                "/shows/1/episodes",
                json!([
                    {"season": 1, "number": 1, "name": "Rose"},
                    {"season": 1, "number": 2, "name": "The End of the World"}
                ]),
            ),
            (
                "/shows/2/episodes",
                json!([
                    {"season": 1, "number": 1, "name": "An Unearthly Child"},
                    {"season": 1, "number": 2, "name": "The Cave of Skulls"}
                ]),
            ),
            (
                "/shows/9/episodes",
                json!([{"season": 1, "number": 1, "name": "Geheimnisse"}]),
            ),
        ]);
        let mut req = request(Mode::Series, vec![a, b, c]);
        req.source = Source::Tvmaze;
        let found = plan(&req, &http).unwrap();
        let status: Vec<Status> = found.items.iter().map(|i| i.status).collect();
        // The little-known namesake of "Dark" raises no doubt.
        assert_eq!(status, [Status::Unsure, Status::Unsure, Status::Ok]);
        assert_eq!(found.groups.len(), 2);
        let who = &found.groups[0];
        assert!(who.unsure && !found.groups[1].unsure);
        assert_eq!(who.chosen, Some(1));
        assert_eq!(who.choices[0].note, "BBC One, GB");
        assert_eq!(who.choices[1].note, "BritBox");

        req.picks.insert(
            who.key.clone(),
            Pick {
                id: Some(2),
                query: None,
            },
        );
        let found = plan(&req, &http).unwrap();
        let status: Vec<Status> = found.items.iter().map(|i| i.status).collect();
        assert_eq!(status, [Status::Ok; 3]);
        assert_eq!(
            file_name(&found.items[1]),
            "Doctor Who - S01E02 - The Cave of Skulls.mkv"
        );
        assert_eq!(
            file_name(&found.items[2]),
            "Dark - S01E01 - Geheimnisse.mkv"
        );
        assert_eq!(found.groups[0].chosen, Some(2));
    }

    #[test]
    fn a_subtitle_is_held_back_with_its_video() {
        let dir = tempfile::tempdir().unwrap();
        let sub = touch(dir.path(), "dune.2021.de.srt");
        let video = touch(dir.path(), "dune.2021.mkv");
        let lone = touch(dir.path(), "dune.2021.remux.en.srt");
        touch(dir.path(), "Dune (2021).mkv");
        let http = FakeHttp::new(vec![(
            "/search/movie",
            json!({"results": [{"id": 2, "title": "Dune", "original_title": "Dune", "release_date": "2021-09-15"}]}),
        )]);
        let items = preview(&request(Mode::Movie, vec![sub, video.clone(), lone]), &http).unwrap();
        assert_eq!(items[1].detail, "target_exists");
        assert_eq!(items[0].status, Status::Conflict);
        assert_eq!(items[0].detail, "video_conflict");
        assert_eq!(items[0].follows.as_ref(), Some(&video));
        // A subtitle without a video of its name stands for itself.
        assert_eq!(items[2].status, Status::Ok);
        assert_eq!(items[2].follows, None);
    }

    #[test]
    fn a_template_can_name_what_the_video_file_holds() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("dune.2021.720p.x264.mkv");
        // The file name is out of date: the file itself holds a wide HEVC picture.
        std::fs::write(&video, crate::video::tests::sample_mkv()).unwrap();
        // The subtitle is given alone and still finds its video in the folder.
        let sub = touch(dir.path(), "dune.2021.720p.x264.de.srt");
        let old = touch(dir.path(), "heat.1995.dvdrip.xvid.avi");
        let plain = touch(dir.path(), "alien.1979.mkv");
        let http = FakeHttp::new(vec![
            (
                "query=dune",
                json!({"results": [{"id": 2, "title": "Dune", "original_title": "Dune", "release_date": "2021-09-15"}]}),
            ),
            (
                "query=heat",
                json!({"results": [{"id": 3, "title": "Heat", "original_title": "Heat", "release_date": "1995-12-15"}]}),
            ),
            (
                "query=alien",
                json!({"results": [{"id": 4, "title": "Alien", "original_title": "Alien", "release_date": "1979-05-25"}]}),
            ),
        ]);
        let mut req = request(Mode::Movie, vec![sub, old, plain]);
        req.template = Some(r"{n} ({y})[ \[{vf} {vc} {lang|upper}\]][ {vc}]".into());
        let items = preview(&req, &http).unwrap();
        let names: Vec<String> = items
            .iter()
            .map(|i| {
                i.target
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            names,
            [
                "Dune (2021) [1080p H265 DE+EN] H265.de.srt",
                // An AVI file is not read; its name says a codec but no language.
                "Heat (1995) XviD.avi",
                // Nothing is known: the optional parts fall away.
                "Alien (1979).mkv",
            ]
        );
    }
}
