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
fn query(video: &Path, wanted: &[String]) -> String {
    let stem = video
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let episode = parse::parse_series_name(&stem);
    let is_episode = episode.season.is_some() && episode.episode.is_some();
    let name = if is_episode {
        episode
    } else {
        parse::parse_name(&stem)
    };
    let mut sorted = wanted.to_vec();
    sorted.sort();
    let mut params: Vec<(&str, String)> = Vec::new();
    if is_episode {
        params.push(("episode_number", name.episode.unwrap_or(0).to_string()));
    }
    params.push(("languages", sorted.join(",")));
    if let Some(hash) = moviehash(video) {
        params.push(("moviehash", hash));
    }
    params.push(("query", name.title.to_lowercase()));
    if is_episode {
        params.push(("season_number", name.season.unwrap_or(0).to_string()));
    }
    params.push(("type", if is_episode { "episode" } else { "movie" }.into()));
    if let Some(year) = name.year.filter(|_| !is_episode) {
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
/// by language as wanted, then those made for exactly this file, then those
/// by people rather than machines, from trusted uploaders, and the most used.
pub fn search(
    net: &dyn Net,
    account: &Account,
    session: &Session,
    video: &Path,
    wanted: &[String],
) -> Result<Vec<Found>, String> {
    let mut bearer = String::new();
    let url = format!("{}?{}", session.url("/subtitles"), query(video, wanted));
    let answer = net.json(false, &url, &session.headers(account, &mut bearer), None)?;
    let flag = |a: &Json, key: &str| a.get(key).and_then(Json::as_bool).unwrap_or(false);
    let mut found: Vec<Found> = answer
        .get("data")
        .and_then(Json::as_array)
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter_map(|entry| {
            let a = entry.get("attributes")?;
            let file = a.get("files")?.as_array()?.first()?;
            Some(Found {
                file_id: file.get("file_id")?.as_u64()?,
                language: a.get("language")?.as_str()?.to_lowercase(),
                release: a
                    .get("release")
                    .and_then(Json::as_str)
                    .or_else(|| file.get("file_name").and_then(Json::as_str))
                    .unwrap_or("")
                    .to_string(),
                downloads: a.get("download_count").and_then(Json::as_u64).unwrap_or(0),
                hearing_impaired: flag(a, "hearing_impaired"),
                trusted: flag(a, "from_trusted"),
                exact: flag(a, "moviehash_match"),
                machine: flag(a, "ai_translated") || flag(a, "machine_translated"),
            })
        })
        .collect();
    let rank = |language: &str| {
        wanted
            .iter()
            .position(|w| w == language)
            .unwrap_or(wanted.len())
    };
    found.sort_by(|a, b| {
        (rank(&a.language), !a.exact, a.machine, !a.trusted)
            .cmp(&(rank(&b.language), !b.exact, b.machine, !b.trusted))
            .then(b.downloads.cmp(&a.downloads))
    });
    Ok(found)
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
    let mut bearer = String::new();
    let body = json!({ "file_id": found.file_id, "sub_format": "srt" });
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
    let part = path.with_extension("srt.part");
    fs::write(&part, &data).map_err(|e| e.to_string())?;
    if path.exists() {
        let _ = fs::remove_file(&part);
        return Err("target_exists".into());
    }
    fs::rename(&part, &path).map_err(|e| e.to_string())?;
    Ok(Saved {
        path,
        remaining: answer.get("remaining").and_then(Json::as_u64),
    })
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
                    json!({ "attributes": {
                        "language": lang, "release": format!("rel{id}"), "download_count": n,
                        "from_trusted": false, "moviehash_match": exact, "ai_translated": ai,
                        "files": [{ "file_id": id, "file_name": "x.srt" }]
                    }})
                };
                return Ok(json!({ "data": [
                    entry(1, "en", 900, false, false),
                    entry(2, "de", 5, false, true),
                    entry(3, "de", 40, false, false),
                    entry(4, "en", 1, true, false),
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
        assert_eq!(ids, [3, 2, 4, 1]);
        let calls = net.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].starts_with("POST https://api.opensubtitles.com/api/v1/login auth=false"));
        assert!(calls[1].starts_with(
            "GET https://vip-api.opensubtitles.com/api/v1/subtitles?episode_number=5&languages=de,en&query=dark&season_number=1&type=episode auth=true"
        ), "{}", calls[1]);
    }

    #[test]
    fn a_film_is_asked_for_with_its_year() {
        let q = query(Path::new("Heat.1995.1080p.BluRay.mkv"), &["en".into()]);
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
