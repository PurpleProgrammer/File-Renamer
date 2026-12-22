//! Subtitles from OpenSubtitles.com.
//!
//! A video is looked up by its fingerprint (size and the sums of its first
//! and last 64 KiB) and by what its name says. Downloads count against the
//! daily allowance of the user's account, so nothing is fetched twice.

use crate::media::{self, VIDEO_EXT};
use crate::parse;
use crate::provider::encode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const HOST: &str = "api.opensubtitles.com";
/// A subtitle file is text; anything larger is not one.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// From this likeness on, an offer's title counts as the title that was asked for.
const TITLE_FITS: f64 = 0.85;

/// The network as this module needs it, so that it can be tested without one.
/// Errors are codes: `subtitle_key_rejected`, `subtitle_quota`, `rate_limited`,
/// `offline: …`, `http_<status>`.
pub trait Net: Send + Sync {
    fn json(
        &self,
        post: bool,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&Json>,
    ) -> Result<Json, String>;
    fn bytes(&self, url: &str) -> Result<Vec<u8>, String>;
}

pub struct UreqNet {
    agent: ureq::Agent,
}

impl Default for UreqNet {
    fn default() -> Self {
        let agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(true)
            .timeout(std::time::Duration::from_secs(30))
            .user_agent(concat!("File Renamer v", env!("CARGO_PKG_VERSION")))
            .build();
        UreqNet { agent }
    }
}

fn net_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::Status(401 | 403, _) => "subtitle_key_rejected".into(),
        ureq::Error::Status(406, _) => "subtitle_quota".into(),
        ureq::Error::Status(429, _) => "rate_limited".into(),
        ureq::Error::Status(code, _) => format!("http_{code}"),
        other => format!("offline: {other}"),
    }
}

impl Net for UreqNet {
    fn json(
        &self,
        post: bool,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&Json>,
    ) -> Result<Json, String> {
        let mut request = if post {
            self.agent.post(url)
        } else {
            self.agent.get(url)
        };
        request = request.set("Accept", "application/json");
        for (name, value) in headers {
            request = request.set(name, value);
        }
        let response = match body {
            Some(body) => request.send_json(body),
            None => request.call(),
        };
        response
            .map_err(net_error)?
            .into_json()
            .map_err(|e| format!("offline: {e}"))
    }

    fn bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        let response = self.agent.get(url).call().map_err(net_error)?;
        let mut data = Vec::new();
        response
            .into_reader()
            .take(MAX_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("offline: {e}"))?;
        if data.len() as u64 > MAX_BYTES {
            return Err("subtitle_too_large".into());
        }
        Ok(data)
    }
}

/// The user's access: the key of their API consumer and, for the full daily
/// allowance, their login.
#[derive(Debug, Clone, Default)]
pub struct Account {
    pub key: String,
    pub user: String,
    pub password: String,
}

/// A login that lasts while the program runs.
#[derive(Debug, Clone, Default)]
pub struct Session {
    token: Option<String>,
    host: Option<String>,
}

impl Session {
    fn url(&self, path: &str) -> String {
        format!(
            "https://{}/api/v1{path}",
            self.host.as_deref().unwrap_or(HOST)
        )
    }

    fn headers<'a>(
        &'a self,
        account: &'a Account,
        bearer: &'a mut String,
    ) -> Vec<(&'a str, &'a str)> {
        let mut headers = vec![("Api-Key", account.key.as_str())];
        if let Some(token) = &self.token {
            *bearer = format!("Bearer {token}");
            headers.push(("Authorization", bearer.as_str()));
        }
        headers
    }

    /// Logs in once, if the account has a login. Without one, the key alone is used.
    pub fn open(&mut self, net: &dyn Net, account: &Account) -> Result<(), String> {
        if account.key.trim().is_empty() {
            return Err("subtitle_key_missing".into());
        }
        if self.token.is_some() || account.user.is_empty() || account.password.is_empty() {
            return Ok(());
        }
        let body = json!({ "username": account.user, "password": account.password });
        let answer = net
            .json(
                true,
                &format!("https://{HOST}/api/v1/login"),
                &[("Api-Key", account.key.as_str())],
                Some(&body),
            )
            .map_err(|e| match e.as_str() {
                "subtitle_key_rejected" => "subtitle_login_rejected".to_string(),
                _ => e,
            })?;
        self.token = answer.get("token").and_then(Json::as_str).map(String::from);
        if self.token.is_none() {
            return Err("subtitle_login_rejected".into());
        }
        // Further requests belong on the host the login names.
        self.host = answer
            .get("base_url")
            .and_then(Json::as_str)
            .filter(|host| host.ends_with("opensubtitles.com") && !host.contains('/'))
            .map(String::from);
        Ok(())
    }
}

/// One subtitle on offer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub file_id: u64,
    pub language: String,
    /// The release the subtitle was made for, as its uploader named it.
    pub release: String,
    pub downloads: u64,
    pub hearing_impaired: bool,
    pub trusted: bool,
    /// Made for exactly this video file.
    pub exact: bool,
    /// Translated by a machine.
    pub machine: bool,
    /// The film or series the subtitle belongs to, e.g. `Dark (2017)`.
    #[serde(default)]
    pub title: String,
    /// Whether that is the title the video's name asks for, or the subtitle
    /// was made for exactly this file. Others are only fetched when chosen by hand.
    #[serde(default)]
    pub fits: bool,
}

/// What a video's name says, for asking and for judging the answers.
struct Wanted {
    title: String,
    year: Option<i32>,
    episode: Option<(u32, u32)>,
    /// The words of the name in lower case: `1080p`, `web`, the release group.
    words: Vec<String>,
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

fn wanted_of(video: &Path) -> Wanted {
    let stem = video
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let series = parse::parse_series_name(&stem);
    match (series.season, series.episode) {
        (Some(season), Some(episode)) => Wanted {
            title: series.title,
            year: None,
            episode: Some((season, episode)),
            words: words(&stem),
        },
        _ => {
            let film = parse::parse_name(&stem);
            Wanted {
                title: film.title,
                year: film.year,
                episode: None,
                words: words(&stem),
            }
        }
    }
}

/// The fingerprint OpenSubtitles knows video files by. Files under 128 KiB have none.
pub fn moviehash(path: &Path) -> Option<String> {
    const CHUNK: u64 = 65536;
    let mut file = fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size < CHUNK * 2 {
        return None;
    }
    let mut hash = size;
    let mut buffer = vec![0u8; CHUNK as usize];
    for start in [0, size - CHUNK] {
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut buffer).ok()?;
        for word in buffer.as_chunks::<8>().0 {
            hash = hash.wrapping_add(u64::from_le_bytes(*word));
        }
    }
    Some(format!("{hash:016x}"))
}

/// Language codes as the user wrote them (`de, EN`), tidied and without repeats.
pub fn languages(text: &str) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for code in text.split([',', ' ', ';']) {
        let code = code.trim().to_lowercase();
        let fits = (2..=5).contains(&code.len())
            && code.chars().all(|c| c.is_ascii_alphabetic() || c == '-');
        if fits && !list.contains(&code) {
            list.push(code);
        }
    }
    list
}

/// The query for a video. Parameters are sorted and in lower case, as the
/// service asks, so that it need not redirect.
fn query(video: &Path, name: &Wanted, wanted: &[String]) -> String {
    let mut sorted = wanted.to_vec();
    sorted.sort();
    let mut params: Vec<(&str, String)> = Vec::new();
    if let Some((_, episode)) = name.episode {
        params.push(("episode_number", episode.to_string()));
    }
    params.push(("languages", sorted.join(",")));
    if let Some(hash) = moviehash(video) {
        params.push(("moviehash", hash));
    }
    params.push(("query", name.title.to_lowercase()));
    if let Some((season, _)) = name.episode {
        params.push(("season_number", season.to_string()));
    }
    let kind = if name.episode.is_some() {
        "episode"
    } else {
        "movie"
    };
    params.push(("type", kind.into()));
    if let Some(year) = name.year {
        params.push(("year", year.to_string()));
    }
    params
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{key}={}", encode(value).replace("%2C", ",")))
        .collect::<Vec<_>>()
        .join("&")
}

/// The subtitles on offer for a video in the wanted languages, best first:
/// by language as wanted, then those made for exactly this file, those by
/// people rather than machines, those whose release is named most like the
/// file, those not written for the hearing impaired, from trusted uploaders,
/// and the most used. The search is by words, so "Dark" also brings "Dark
/// Matter": offers for another title are left out where one for this title
/// exists.
pub fn search(
    net: &dyn Net,
    account: &Account,
    session: &Session,
    video: &Path,
    wanted: &[String],
) -> Result<Vec<Found>, String> {
    let mut bearer = String::new();
    let name = wanted_of(video);
    let url = format!(
        "{}?{}",
        session.url("/subtitles"),
        query(video, &name, wanted)
    );
    let answer = net.json(false, &url, &session.headers(account, &mut bearer), None)?;
    Ok(offers(&answer, &name, wanted))
}

/// An episode that subtitles are looked for without a video at hand.
#[derive(Debug, Clone)]
pub struct EpisodeOf<'a> {
    pub series: &'a str,
    /// The series at TMDb; tells it from others of the same name.
    pub tmdb_id: Option<u64>,
    pub season: u32,
    pub number: u32,
}

/// The subtitles on offer for an episode, best first as in [`search`].
pub fn search_episode(
    net: &dyn Net,
    account: &Account,
    session: &Session,
    episode: &EpisodeOf,
    wanted: &[String],
) -> Result<Vec<Found>, String> {
    let mut bearer = String::new();
    let mut sorted = wanted.to_vec();
    sorted.sort();
    let series = match episode.tmdb_id {
        Some(id) => format!("parent_tmdb_id={id}"),
        None => format!("query={}", encode(&episode.series.to_lowercase())),
    };
    let url = format!(
        "{}?episode_number={}&languages={}&{series}&season_number={}&type=episode",
        session.url("/subtitles"),
        episode.number,
        sorted.join(","),
        episode.season
    );
    let answer = net.json(false, &url, &session.headers(account, &mut bearer), None)?;
    let name = Wanted {
        title: episode.series.to_string(),
        year: None,
        episode: Some((episode.season, episode.number)),
        words: Vec::new(),
    };
    let mut found = offers(&answer, &name, wanted);
    if episode.tmdb_id.is_some() {
        // Asked for by its id, it is the right series under any name.
        found.iter_mut().for_each(|f| f.fits = true);
    }
    Ok(found)
}

/// What an answer offers, best first.
fn offers(answer: &Json, name: &Wanted, wanted: &[String]) -> Vec<Found> {
    let flag = |a: &Json, key: &str| a.get(key).and_then(Json::as_bool).unwrap_or(false);
    // Each offer with how well its title fits and how much its release is named like the file.
    let mut found: Vec<(Found, f64, usize)> = answer
        .get("data")
        .and_then(Json::as_array)
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter_map(|entry| {
            let a = entry.get("attributes")?;
            let file = a.get("files")?.as_array()?.first()?;
            let details = a.get("feature_details");
            let text = |key: &str| {
                details
                    .and_then(|d| d.get(key))
                    .and_then(Json::as_str)
                    .unwrap_or("")
            };
            let title = match text("parent_title") {
                "" => text("title"),
                parent => parent,
            };
            let year = details
                .and_then(|d| d.get("year"))
                .and_then(Json::as_i64)
                .filter(|year| *year > 0);
            let mut fit = if title.is_empty() {
                0.0
            } else {
                parse::similarity(title, &name.title)
            };
            // A film of the same name from another year is another film.
            if let (Some(want), Some(have)) = (name.year, year) {
                if (i64::from(want) - have).abs() > 1 {
                    fit = fit.min(0.5);
                }
            }
            let release = a
                .get("release")
                .and_then(Json::as_str)
                .or_else(|| file.get("file_name").and_then(Json::as_str))
                .unwrap_or("")
                .to_string();
            let own = words(&release);
            let shared = name.words.iter().filter(|w| own.contains(w)).count();
            let exact = flag(a, "moviehash_match");
            let found = Found {
                fits: exact || fit >= TITLE_FITS,
                title: match year {
                    Some(year) if !title.is_empty() => format!("{title} ({year})"),
                    _ => title.to_string(),
                },
                file_id: file.get("file_id")?.as_u64()?,
                language: a.get("language")?.as_str()?.to_lowercase(),
                release,
                downloads: a.get("download_count").and_then(Json::as_u64).unwrap_or(0),
                hearing_impaired: flag(a, "hearing_impaired"),
                trusted: flag(a, "from_trusted"),
                exact,
                machine: flag(a, "ai_translated") || flag(a, "machine_translated"),
            };
            Some((found, fit, shared))
        })
        .collect();
    if found.iter().any(|(found, _, _)| found.fits) {
        found.retain(|(found, _, _)| found.fits);
    }
    let rank = |language: &str| {
        wanted
            .iter()
            .position(|w| w == language)
            .unwrap_or(wanted.len())
    };
    found.sort_by(|(a, _, a_shared), (b, _, b_shared)| {
        (rank(&a.language), !a.exact, a.machine)
            .cmp(&(rank(&b.language), !b.exact, b.machine))
            .then(b_shared.cmp(a_shared))
            .then((a.hearing_impaired, !a.trusted).cmp(&(b.hearing_impaired, !b.trusted)))
            .then(b.downloads.cmp(&a.downloads))
    });
    found.into_iter().map(|(found, _, _)| found).collect()
}

/// Where the subtitle of a video in a language goes: `Film.de.srt` beside `Film.mkv`.
pub fn target(video: &Path, language: &str) -> PathBuf {
    let stem = video
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    video.with_file_name(format!("{stem}.{language}.srt"))
}

/// Whether the video already has a subtitle in the language, or one without a language.
pub fn has_subtitle(video: &Path, language: &str) -> bool {
    target(video, language).exists() || video.with_extension("srt").exists()
}

/// A subtitle that was fetched and saved.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Saved {
    pub path: PathBuf,
    /// Downloads left today, where the service says so.
    pub remaining: Option<u64>,
}

/// The text of a subtitle, and the downloads left today where the service says so.
pub fn fetch(
    net: &dyn Net,
    account: &Account,
    session: &Session,
    file_id: u64,
) -> Result<(Vec<u8>, Option<u64>), String> {
    let mut bearer = String::new();
    let body = json!({ "file_id": file_id, "sub_format": "srt" });
    let answer = net.json(
        true,
        &session.url("/download"),
        &session.headers(account, &mut bearer),
        Some(&body),
    )?;
    let link = answer
        .get("link")
        .and_then(Json::as_str)
        .filter(|link| link.starts_with("https://"))
        .ok_or("subtitle_quota")?;
    let data = net.bytes(link)?;
    if data.is_empty() {
        return Err("subtitle_empty".into());
    }
    Ok((data, answer.get("remaining").and_then(Json::as_u64)))
}

/// Fetches a subtitle and saves it beside the video. An existing file is never
/// overwritten (`target_exists`), and nothing is fetched in that case.
pub fn download(
    net: &dyn Net,
    account: &Account,
    session: &Session,
    video: &Path,
    found: &Found,
) -> Result<Saved, String> {
    let path = target(video, &found.language);
    if path.exists() {
        return Err("target_exists".into());
    }
    let (data, remaining) = fetch(net, account, session, found.file_id)?;
    let part = path.with_extension("srt.part");
    fs::write(&part, &data).map_err(|e| e.to_string())?;
    if path.exists() {
        let _ = fs::remove_file(&part);
        return Err("target_exists".into());
    }
    fs::rename(&part, &path).map_err(|e| e.to_string())?;
    Ok(Saved { path, remaining })
}

/// The videos among `paths`; folders are searched, with `recursive` also their subfolders.
pub fn videos(paths: &[PathBuf], recursive: bool) -> Vec<PathBuf> {
    crate::engine::expand_paths(paths, recursive, crate::engine::Mode::General)
        .into_iter()
        .filter(|path| VIDEO_EXT.contains(&media::extension(path).as_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeNet {
        calls: Mutex<Vec<String>>,
    }

    impl Net for FakeNet {
        fn json(
            &self,
            post: bool,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&Json>,
        ) -> Result<Json, String> {
            let auth = headers.iter().any(|(name, _)| *name == "Authorization");
            self.calls.lock().unwrap().push(format!(
                "{} {url} auth={auth} {}",
                if post { "POST" } else { "GET" },
                body.map(Json::to_string).unwrap_or_default()
            ));
            assert!(headers.contains(&("Api-Key", "key")));
            if url.ends_with("/login") {
                return Ok(json!({ "token": "jwt", "base_url": "vip-api.opensubtitles.com" }));
            }
            if url.contains("/subtitles?") {
                let entry = |id: u64, lang: &str, n: u64, exact: bool, ai: bool| {
                    let (parent, release) = match id {
                        5 => ("Dark Matter", "Dark.Matter.S01E05.German.1080p".to_string()),
                        6 => ("Dark", "Dark.S01E05.German.1080p.WEB".to_string()),
                        _ => ("Dark", format!("rel{id}")),
                    };
                    json!({ "attributes": {
                        "feature_details": { "parent_title": parent, "title": "Truths", "year": 2017 },
                        "language": lang, "release": release, "download_count": n,
                        "from_trusted": false, "moviehash_match": exact, "ai_translated": ai,
                        "files": [{ "file_id": id, "file_name": "x.srt" }]
                    }})
                };
                // Nothing was made for the holiday film itself.
                let made_for_file = !url.contains("query=holiday");
                return Ok(json!({ "data": [
                    entry(1, "en", 900, false, false),
                    entry(2, "de", 5, false, true),
                    entry(3, "de", 40, false, false),
                    entry(4, "en", 1, made_for_file, false),
                    entry(5, "de", 99999, false, false),
                    entry(6, "de", 2, false, false),
                    { "attributes": { "language": "de", "files": [] } }
                ]}));
            }
            Ok(json!({ "link": "https://dl.example/sub.srt", "remaining": 18 }))
        }

        fn bytes(&self, url: &str) -> Result<Vec<u8>, String> {
            self.calls.lock().unwrap().push(format!("FETCH {url}"));
            Ok(b"1\n00:00:01,000 --> 00:00:02,000\nHallo\n".to_vec())
        }
    }

    fn account() -> Account {
        Account {
            key: "key".into(),
            user: "me".into(),
            password: "pw".into(),
        }
    }

    #[test]
    fn the_fingerprint_follows_the_known_recipe() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("small.mkv");
        fs::write(&small, vec![1u8; 1000]).unwrap();
        assert_eq!(moviehash(&small), None);
        // 131072 bytes of 0x01: the size plus twice 8192 words of 0x0101010101010101.
        let file = dir.path().join("film.mkv");
        fs::write(&file, vec![1u8; 131072]).unwrap();
        let expected = 131072u64.wrapping_add(0x0101010101010101u64.wrapping_mul(16384));
        assert_eq!(moviehash(&file), Some(format!("{expected:016x}")));
    }

    #[test]
    fn a_search_asks_tidily_and_puts_the_best_first() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("Dark.S01E05.German.1080p.mkv");
        fs::write(&video, b"x").unwrap();
        let net = FakeNet::default();
        let mut session = Session::default();
        session.open(&net, &account()).unwrap();
        // A second opening does not log in again.
        session.open(&net, &account()).unwrap();
        let wanted = languages("de, EN,de");
        assert_eq!(wanted, ["de", "en"]);
        let found = search(&net, &account(), &session, &video, &wanted).unwrap();
        let ids: Vec<u64> = found.iter().map(|f| f.file_id).collect();
        // Not 5: that is another series. 6 is named most like the file.
        assert_eq!(ids, [6, 3, 2, 4, 1]);
        assert_eq!(found[0].title, "Dark (2017)");
        assert!(found.iter().all(|f| f.fits));

        // A name the service knows nothing of: the offers stay, marked as not fitting.
        let other = dir.path().join("Holiday.at.the.Lake.S01E05.mkv");
        let found = search(&net, &account(), &session, &other, &wanted).unwrap();
        assert_eq!(found.len(), 6);
        assert!(found.iter().all(|f| !f.fits));
        let calls = net.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert!(calls[0].starts_with("POST https://api.opensubtitles.com/api/v1/login auth=false"));
        assert!(calls[1].starts_with(
            "GET https://vip-api.opensubtitles.com/api/v1/subtitles?episode_number=5&languages=de,en&query=dark&season_number=1&type=episode auth=true"
        ), "{}", calls[1]);
    }

    #[test]
    fn an_episode_is_asked_for_by_the_id_of_its_series() {
        let net = FakeNet::default();
        let mut episode = EpisodeOf {
            series: "Dark & Co",
            tmdb_id: Some(70523),
            season: 1,
            number: 5,
        };
        let session = Session::default();
        let wanted = ["en".to_string()];
        let found = search_episode(&net, &account(), &session, &episode, &wanted).unwrap();
        assert!(found.iter().all(|f| f.fits));
        assert_eq!(found[0].language, "en");
        episode.tmdb_id = None;
        search_episode(&net, &account(), &session, &episode, &wanted).unwrap();
        let calls = net.calls.lock().unwrap();
        assert!(calls[0].contains(
            "?episode_number=5&languages=en&parent_tmdb_id=70523&season_number=1&type=episode "
        ));
        assert!(
            calls[1].contains("&query=dark%20%26%20co&season_number=1&"),
            "{}",
            calls[1]
        );
    }

    #[test]
    fn a_film_is_asked_for_with_its_year() {
        let video = Path::new("Heat.1995.1080p.BluRay.mkv");
        let q = query(video, &wanted_of(video), &["en".into()]);
        assert_eq!(q, "languages=en&query=heat&type=movie&year=1995");
    }

    #[test]
    fn a_download_lands_beside_the_video_and_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("Heat (1995).mkv");
        fs::write(&video, b"x").unwrap();
        let net = FakeNet::default();
        let found = Found {
            file_id: 7,
            language: "de".into(),
            release: String::new(),
            downloads: 0,
            hearing_impaired: false,
            trusted: false,
            exact: false,
            machine: false,
            title: String::new(),
            fits: true,
        };
        let session = Session::default();
        assert!(!has_subtitle(&video, "de"));
        let saved = download(&net, &account(), &session, &video, &found).unwrap();
        assert_eq!(saved.path, dir.path().join("Heat (1995).de.srt"));
        assert_eq!(saved.remaining, Some(18));
        assert!(fs::read_to_string(&saved.path).unwrap().contains("Hallo"));
        assert!(has_subtitle(&video, "de"));
        // The second time nothing is asked for at all.
        let before = net.calls.lock().unwrap().len();
        let again = download(&net, &account(), &session, &video, &found);
        assert_eq!(again.unwrap_err(), "target_exists");
        assert_eq!(net.calls.lock().unwrap().len(), before);
    }

    #[test]
    fn without_a_key_nothing_is_sent() {
        let net = FakeNet::default();
        let mut session = Session::default();
        let error = session.open(&net, &Account::default()).unwrap_err();
        assert_eq!(error, "subtitle_key_missing");
        assert!(net.calls.lock().unwrap().is_empty());
    }
}
