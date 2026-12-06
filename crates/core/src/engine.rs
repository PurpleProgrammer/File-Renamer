//! Builds the preview: for every file, the name it would get.

use crate::media::{self, AUDIO_EXT, PHOTO_EXT, SUBTITLE_EXT, VIDEO_EXT};
use crate::parse::{normalize, parse_name, similarity, tidy_title, title_within, ParsedName};
use crate::provider::{Episode, Http, Lookup, Movie, Series, Source};
use crate::rules::{self, Rule};
use crate::template::{Template, Value, Values};
use crate::Error;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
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
            Mode::Music => "{artist} - {title}",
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
    /// Overrides the title read from the file names (movies and series).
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
}

static SUB_LANG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.([a-z]{2,3}(?:\.(?:forced|sdh|cc))?)$").unwrap());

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
}

pub fn preview(req: &Request, http: &dyn Http) -> Result<Vec<Item>, Error> {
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

    match req.mode {
        Mode::Movie => lookup_movies(req, http, &mut works),
        Mode::Series => lookup_series(req, http, &mut works),
        Mode::Music => {
            for (work, path) in works.iter_mut().zip(&req.files) {
                match media::music_values(path, &mut work.values) {
                    Ok(()) => work.matched = "tags".into(),
                    Err(e) if e == "no_tags" => work.problem = Some(e),
                    Err(_) => work.problem = Some("unreadable".into()),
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

    let mut items: Vec<Item> = Vec::with_capacity(works.len());
    for (i, (work, path)) in works.iter().zip(&req.files).enumerate() {
        let mut item = Item {
            source: path.clone(),
            target: None,
            status: Status::NoMatch,
            detail: String::new(),
            matched: work.matched.clone(),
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
    Ok(items)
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
        if let Some(m) = SUB_LANG.find(&stem) {
            suffix = m.as_str().to_lowercase();
            stem.truncate(m.start());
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
    let mut parsed = parse_name(&stem);
    if matches!(req.mode, Mode::Movie | Mode::Series) {
        fill_from_folders(path, &mut parsed);
    }
    if parsed.title.is_empty() {
        parsed.title = tidy_title(&stem);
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
    Work {
        values,
        parsed,
        suffix,
        matched: String::new(),
        problem: None,
    }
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
        language: req.language.clone(),
    }
}

fn lookup_movies(req: &Request, http: &dyn Http, works: &mut [Work]) {
    let lookup = lookup(req, http);
    let mut cache: HashMap<(String, Option<i32>), Result<Option<Movie>, String>> = HashMap::new();
    for work in works.iter_mut() {
        let key = (normalize(&work.parsed.title), work.parsed.year);
        let found = cache.entry(key).or_insert_with(|| {
            lookup
                .search_movie(&work.parsed.title, work.parsed.year)
                .map(|list| list.into_iter().find(|m| movie_fits(m, &work.parsed)))
                .map_err(|e| error_code(&e))
        });
        match found {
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
}

type SeriesData = Result<Option<(Series, Vec<Episode>)>, String>;

fn lookup_series(req: &Request, http: &dyn Http, works: &mut [Work]) {
    let lookup = lookup(req, http);
    // Seasons needed per series, so TMDb is asked once per season.
    // The year belongs to the key: "Doctor Who (1963)" and "Doctor Who (2005)" differ.
    let mut seasons: HashMap<(String, Option<i32>), BTreeSet<u32>> = HashMap::new();
    for work in works.iter() {
        if let Some(s) = work.parsed.season {
            seasons
                .entry((normalize(&work.parsed.title), work.parsed.year))
                .or_default()
                .insert(s);
        }
    }
    let mut cache: HashMap<(String, Option<i32>), SeriesData> = HashMap::new();
    for work in works.iter_mut() {
        let (Some(season), Some(number)) = (work.parsed.season, work.parsed.episode) else {
            work.problem = Some("no_episode_number".into());
            continue;
        };
        let key = (normalize(&work.parsed.title), work.parsed.year);
        let data = cache.entry(key.clone()).or_insert_with(|| {
            let found = lookup
                .search_series(&work.parsed.title, work.parsed.year)
                .map_err(|e| error_code(&e))?;
            let Some(series) = found
                .into_iter()
                .next()
                .filter(|s| similarity(&s.name, &work.parsed.title) >= 0.5)
            else {
                return Ok(None);
            };
            let wanted: Vec<u32> = seasons
                .get(&key)
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default();
            let episodes = lookup
                .episodes(series.id, &wanted)
                .map_err(|e| error_code(&e))?;
            Ok(Some((series, episodes)))
        });
        match data {
            Ok(Some((series, episodes))) => {
                let last = work
                    .parsed
                    .episode_end
                    .filter(|end| *end > number)
                    .unwrap_or(number);
                let hits: Vec<&Episode> = (number..=last)
                    .filter_map(|n| {
                        episodes
                            .iter()
                            .find(|e| e.season == season && e.number == n)
                    })
                    .collect();
                if hits.is_empty() {
                    work.problem = Some("no_episode".into());
                    work.matched = series.name.clone();
                    continue;
                }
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
            }
            Ok(None) => work.problem = Some("no_match".into()),
            Err(code) => work.problem = Some(code.clone()),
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
            query: None,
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
}
