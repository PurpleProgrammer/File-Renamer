//! Online lookups for movies and series.
//!
//! Three sources are supported: TMDb (movies and series, needs the user's own API key),
//! TVmaze (series only, no key) and TheTVDB (series only, needs a key and, for
//! most keys, the PIN of a subscription).

use crate::parse::similarity;
use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// Minimal HTTP interface so lookups can be tested without a network.
pub trait Http: Send + Sync {
    fn get(&self, url: &str, bearer: Option<&str>) -> Result<Json, Error>;

    /// Sends JSON, for sources that hand out a token for a key.
    fn post(&self, _url: &str, _body: &Json) -> Result<Json, Error> {
        Err(Error::Unsupported("post".into()))
    }
}

pub struct UreqHttp {
    agent: ureq::Agent,
}

impl Default for UreqHttp {
    fn default() -> Self {
        let agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(true)
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(concat!("FileRenamer/", env!("CARGO_PKG_VERSION")))
            .build();
        UreqHttp { agent }
    }
}

impl Http for UreqHttp {
    fn get(&self, url: &str, bearer: Option<&str>) -> Result<Json, Error> {
        let mut req = self.agent.get(url).set("Accept", "application/json");
        if let Some(token) = bearer {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        read(req.call())
    }

    fn post(&self, url: &str, body: &Json) -> Result<Json, Error> {
        let req = self.agent.post(url).set("Accept", "application/json");
        read(req.send_json(body))
    }
}

/// The JSON of an answer, or the code of what went wrong.
// The error is as large as ureq makes it.
#[allow(clippy::result_large_err)]
fn read(answer: Result<ureq::Response, ureq::Error>) -> Result<Json, Error> {
    match answer {
        Ok(resp) => resp
            .into_json::<Json>()
            .map_err(|e| Error::Http(e.to_string())),
        Err(ureq::Error::Status(401, _)) => Err(Error::Http("api_key_rejected".into())),
        Err(ureq::Error::Status(404, _)) => Err(Error::Http("not_found".into())),
        Err(ureq::Error::Status(429, _)) => Err(Error::Http("rate_limited".into())),
        Err(ureq::Error::Status(code, _)) => Err(Error::Http(format!("http_{code}"))),
        Err(e) => Err(Error::Http(format!("offline: {e}"))),
    }
}

/// Remembers successful answers, so editing a template does not ask the source again.
#[derive(Default)]
pub struct CachedHttp<H: Http> {
    inner: H,
    cache: std::sync::Mutex<std::collections::HashMap<String, Json>>,
    /// Answers to what was sent, i.e. tokens, by address and content.
    tokens: std::sync::Mutex<std::collections::HashMap<String, Json>>,
}

impl<H: Http> CachedHttp<H> {
    pub fn new(inner: H) -> Self {
        CachedHttp {
            inner,
            cache: Default::default(),
            tokens: Default::default(),
        }
    }

    pub fn clear(&self) {
        self.cache.lock().unwrap().clear();
        self.tokens.lock().unwrap().clear();
    }
}

impl<H: Http> Http for CachedHttp<H> {
    fn get(&self, url: &str, bearer: Option<&str>) -> Result<Json, Error> {
        if let Some(hit) = self.cache.lock().unwrap().get(url) {
            return Ok(hit.clone());
        }
        let json = self.inner.get(url, bearer).inspect_err(|e| {
            // A token runs out after a while; the next one must be a new one.
            if is_rejected(e) {
                self.tokens.lock().unwrap().clear();
            }
        })?;
        self.cache
            .lock()
            .unwrap()
            .insert(url.to_string(), json.clone());
        Ok(json)
    }

    fn post(&self, url: &str, body: &Json) -> Result<Json, Error> {
        let key = format!("{url}\n{body}");
        if let Some(hit) = self.tokens.lock().unwrap().get(&key) {
            return Ok(hit.clone());
        }
        let json = self.inner.post(url, body)?;
        self.tokens.lock().unwrap().insert(key, json.clone());
        Ok(json)
    }
}

fn is_rejected(e: &Error) -> bool {
    matches!(e, Error::Http(code) if code == "api_key_rejected")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Tmdb,
    Tvmaze,
    Tvdb,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Movie {
    pub id: u64,
    pub title: String,
    pub original_title: String,
    pub year: Option<i32>,
    /// How many people rated the film at the source; tells the well-known
    /// "Heat" from its namesakes.
    #[serde(default)]
    pub votes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub id: u64,
    pub name: String,
    pub year: Option<i32>,
    /// Another name of the series that fits the search better than `name`:
    /// "Haus des Geldes" for "La Casa de Papel".
    #[serde(default)]
    pub aka: Option<String>,
    /// Where the series comes from, e.g. "BBC One, GB"; tells namesakes apart.
    #[serde(default)]
    pub note: String,
    /// How well known the series is at the source: the number of ratings at
    /// TMDb, the weight from 0 to 100 at TVmaze. TheTVDB's search gives none.
    #[serde(default)]
    pub renown: u64,
}

impl Series {
    /// How well the series fits a title, by its name or its other name.
    pub fn likeness(&self, title: &str) -> f64 {
        let aka = self.aka.as_deref().map_or(0.0, |a| similarity(a, title));
        similarity(&self.name, title).max(aka)
    }
}

/// A name that fits this well needs no second opinion.
const CLEAR_MATCH: f64 = 0.8;
/// How many uncertain results are checked for other names.
const AKA_CHECKS: usize = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    pub season: u32,
    pub number: u32,
    pub title: String,
    pub airdate: Option<String>,
}

pub struct Lookup<'a> {
    pub http: &'a dyn Http,
    pub source: Source,
    pub api_key: Option<String>,
    /// The PIN of the user's subscription at TheTVDB, for keys that need one.
    pub tvdb_pin: Option<String>,
    /// Language code such as `de` or `en-US`; used by TMDb and TheTVDB.
    pub language: String,
}

const TMDB: &str = "https://api.themoviedb.org/3";
const TVMAZE: &str = "https://api.tvmaze.com";
const TVDB: &str = "https://api4.thetvdb.com/v4";
/// TheTVDB hands out 500 episodes at a time; no series has this many pages.
const TVDB_PAGES: usize = 100;

impl Lookup<'_> {
    fn tmdb(&self, path: &str, params: &[(&str, String)]) -> Result<Json, Error> {
        let key = self
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or(Error::MissingApiKey)?;
        let mut url = format!("{TMDB}{path}?language={}", encode(&self.language));
        for (k, v) in params {
            url.push_str(&format!("&{k}={}", encode(v)));
        }
        // TMDb issues a short v3 key (query parameter) and a long v4 token (bearer).
        if key.len() > 40 {
            self.http.get(&url, Some(key))
        } else {
            url.push_str(&format!("&api_key={}", encode(key)));
            self.http.get(&url, None)
        }
    }

    /// A token for TheTVDB, which wants one instead of the key.
    fn tvdb_token(&self) -> Result<String, Error> {
        let given = |text: &Option<String>| {
            text.as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(String::from)
        };
        let key =
            given(&self.api_key).ok_or_else(|| Error::Unsupported("missing_tvdb_key".into()))?;
        let mut body = serde_json::json!({ "apikey": key });
        if let Some(pin) = given(&self.tvdb_pin) {
            body["pin"] = pin.into();
        }
        let json = self
            .http
            .post(&format!("{TVDB}/login"), &body)
            .map_err(tvdb_error)?;
        json.pointer("/data/token")
            .and_then(Json::as_str)
            .map(String::from)
            .ok_or_else(|| Error::Http("tvdb_key_rejected".into()))
    }

    fn tvdb(&self, path: &str) -> Result<Json, Error> {
        let url = format!("{TVDB}{path}");
        let answer = match self.http.get(&url, Some(&self.tvdb_token()?)) {
            // The token was kept from earlier and has run out.
            Err(e) if is_rejected(&e) => self.http.get(&url, Some(&self.tvdb_token()?)),
            other => other,
        };
        answer.map_err(tvdb_error)
    }

    /// The episodes of a series in the order TheTVDB shows them, with titles
    /// in one language or, without one, in that of the series.
    fn tvdb_episodes(&self, series_id: u64, language: Option<&str>) -> Result<Vec<Episode>, Error> {
        let lang = language.map(|l| format!("/{l}")).unwrap_or_default();
        let mut all = Vec::new();
        for page in 0..TVDB_PAGES {
            let json = self.tvdb(&format!(
                "/series/{series_id}/episodes/default{lang}?page={page}"
            ))?;
            let list = json
                .pointer("/data/episodes")
                .and_then(Json::as_array)
                .map(|a| a.as_slice())
                .unwrap_or(&[]);
            all.extend(list.iter().filter_map(|e| {
                Some(Episode {
                    season: e.get("seasonNumber")?.as_u64()? as u32,
                    number: e.get("number")?.as_u64()? as u32,
                    title: str_of(e, "name"),
                    airdate: e.get("aired").and_then(Json::as_str).map(String::from),
                })
            }));
            let more = json.pointer("/links/next").is_some_and(|n| !n.is_null());
            if list.is_empty() || !more {
                break;
            }
        }
        Ok(all)
    }

    /// Every episode of a series at TheTVDB. A title that is missing in the
    /// wanted language is taken from English, then from the original.
    fn tvdb_all_episodes(&self, series_id: u64) -> Result<Vec<Episode>, Error> {
        let wanted = tvdb_language(&self.language);
        let mut all: Vec<Episode> = Vec::new();
        let mut asked: Vec<Option<&str>> = vec![Some(&wanted)];
        if wanted != "eng" {
            asked.push(Some("eng"));
        }
        asked.push(None);
        for language in asked {
            let list = match self.tvdb_episodes(series_id, language) {
                Ok(list) => list,
                // The series is not translated into this language.
                Err(Error::Http(code))
                    if language.is_some() && (code == "not_found" || code == "http_400") =>
                {
                    continue
                }
                Err(e) => return Err(e),
            };
            if all.is_empty() {
                all = list;
            } else {
                let titles: std::collections::HashMap<(u32, u32), String> = list
                    .into_iter()
                    .map(|e| ((e.season, e.number), e.title))
                    .collect();
                for episode in all.iter_mut().filter(|e| e.title.is_empty()) {
                    if let Some(title) = titles.get(&(episode.season, episode.number)) {
                        episode.title = title.clone();
                    }
                }
            }
            if !all.is_empty() && all.iter().all(|e| !e.title.is_empty()) {
                break;
            }
        }
        Ok(all)
    }

    pub fn search_movie(&self, title: &str, year: Option<i32>) -> Result<Vec<Movie>, Error> {
        if self.source != Source::Tmdb {
            return Err(Error::Unsupported("movies_need_tmdb".into()));
        }
        let mut params = vec![("query", title.to_string())];
        if let Some(y) = year {
            params.push(("year", y.to_string()));
        }
        let json = self.tmdb("/search/movie", &params)?;
        let mut movies: Vec<Movie> = results(&json)
            .iter()
            .filter_map(|m| {
                Some(Movie {
                    id: m.get("id")?.as_u64()?,
                    title: m.get("title")?.as_str()?.to_string(),
                    original_title: str_of(m, "original_title"),
                    year: year_of(m.get("release_date")),
                    votes: m.get("vote_count").and_then(Json::as_u64).unwrap_or(0),
                })
            })
            .collect();
        // A wrong year in the file name should not hide the film entirely.
        if movies.is_empty() && year.is_some() {
            return self.search_movie(title, None);
        }
        rank(&mut movies, title, year, |m| {
            (
                similarity(&m.title, title).max(similarity(&m.original_title, title)),
                m.year,
            )
        });
        Ok(movies)
    }

    /// The film with this id, for a match chosen by hand.
    pub fn movie(&self, id: u64) -> Result<Movie, Error> {
        if self.source != Source::Tmdb {
            return Err(Error::Unsupported("movies_need_tmdb".into()));
        }
        let json = self.tmdb(&format!("/movie/{id}"), &[])?;
        Ok(Movie {
            id,
            title: str_of(&json, "title"),
            original_title: str_of(&json, "original_title"),
            year: year_of(json.get("release_date")),
            votes: json.get("vote_count").and_then(Json::as_u64).unwrap_or(0),
        })
    }

    /// The series with this id, for a match chosen by hand.
    pub fn series(&self, id: u64) -> Result<Series, Error> {
        match self.source {
            Source::Tmdb => {
                let json = self.tmdb(&format!("/tv/{id}"), &[])?;
                Ok(tmdb_series(&json).ok_or_else(|| Error::Http("not_found".into()))?)
            }
            Source::Tvmaze => {
                let json = self.http.get(&format!("{TVMAZE}/shows/{id}"), None)?;
                Ok(tvmaze_series(&json).ok_or_else(|| Error::Http("not_found".into()))?)
            }
            Source::Tvdb => {
                let json = self.tvdb(&format!(
                    "/series/{id}/extended?meta=translations&short=true"
                ))?;
                let data = json.get("data").unwrap_or(&Json::Null);
                Ok(tvdb_series(data, "", &self.language)
                    .ok_or_else(|| Error::Http("not_found".into()))?)
            }
        }
    }

    pub fn search_series(&self, title: &str, year: Option<i32>) -> Result<Vec<Series>, Error> {
        let mut list: Vec<Series> = match self.source {
            Source::Tmdb => {
                let json = self.tmdb("/search/tv", &[("query", title.to_string())])?;
                results(&json).iter().filter_map(tmdb_series).collect()
            }
            Source::Tvmaze => {
                let url = format!("{TVMAZE}/search/shows?q={}", encode(title));
                let json = self.http.get(&url, None)?;
                json.as_array()
                    .map(|a| a.as_slice())
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|entry| tvmaze_series(entry.get("show")?))
                    .collect()
            }
            Source::Tvdb => {
                let json = self.tvdb(&format!("/search?query={}&type=series", encode(title)))?;
                json.get("data")
                    .and_then(Json::as_array)
                    .map(|a| a.as_slice())
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|s| tvdb_series(s, title, &self.language))
                    .collect()
            }
        };
        if self.source == Source::Tvmaze {
            // TVmaze finds series by their other names too but returns only the
            // main one. Where that does not fit, look the other names up.
            for series in list
                .iter_mut()
                .filter(|s| similarity(&s.name, title) < CLEAR_MATCH)
                .take(AKA_CHECKS)
            {
                series.aka = self.best_aka(series.id, title);
            }
        }
        rank(&mut list, title, year, |s| (s.likeness(title), s.year));
        Ok(list)
    }

    /// The other name of a TVmaze series that fits the title best.
    fn best_aka(&self, series_id: u64, title: &str) -> Option<String> {
        let json = self
            .http
            .get(&format!("{TVMAZE}/shows/{series_id}/akas"), None)
            .ok()?;
        json.as_array()?
            .iter()
            .filter_map(|a| a.get("name")?.as_str())
            .max_by(|a, b| {
                similarity(a, title)
                    .partial_cmp(&similarity(b, title))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(String::from)
    }

    /// Every episode of the series, for names that give no season.
    pub fn all_episodes(&self, series_id: u64) -> Result<Vec<Episode>, Error> {
        match self.source {
            Source::Tvmaze | Source::Tvdb => self.episodes(series_id, &[]),
            Source::Tmdb => {
                let json = self.tmdb(&format!("/tv/{series_id}"), &[])?;
                let seasons: Vec<u32> = json
                    .get("seasons")
                    .and_then(Json::as_array)
                    .map(|a| a.as_slice())
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|s| Some(s.get("season_number")?.as_u64()? as u32))
                    .collect();
                self.episodes(series_id, &seasons)
            }
        }
    }

    /// Episodes of the given seasons. TVmaze and TheTVDB always return the whole series.
    pub fn episodes(&self, series_id: u64, seasons: &[u32]) -> Result<Vec<Episode>, Error> {
        match self.source {
            Source::Tvdb => self.tvdb_all_episodes(series_id),
            Source::Tmdb => {
                let mut all = Vec::new();
                for season in seasons {
                    let json = match self.tmdb(&format!("/tv/{series_id}/season/{season}"), &[]) {
                        Ok(j) => j,
                        Err(Error::Http(code)) if code == "not_found" => continue,
                        Err(e) => return Err(e),
                    };
                    for e in json
                        .get("episodes")
                        .and_then(Json::as_array)
                        .unwrap_or(&Vec::new())
                    {
                        if let Some(number) = e.get("episode_number").and_then(Json::as_u64) {
                            all.push(Episode {
                                season: *season,
                                number: number as u32,
                                title: str_of(e, "name"),
                                airdate: e.get("air_date").and_then(Json::as_str).map(String::from),
                            });
                        }
                    }
                }
                Ok(all)
            }
            Source::Tvmaze => {
                let json = self
                    .http
                    .get(&format!("{TVMAZE}/shows/{series_id}/episodes"), None)?;
                Ok(json
                    .as_array()
                    .map(|a| a.as_slice())
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|e| {
                        Some(Episode {
                            season: e.get("season")?.as_u64()? as u32,
                            number: e.get("number")?.as_u64()? as u32,
                            title: str_of(e, "name"),
                            airdate: e.get("airdate").and_then(Json::as_str).map(String::from),
                        })
                    })
                    .collect())
            }
        }
    }
}

fn tmdb_series(s: &Json) -> Option<Series> {
    let original = str_of(s, "original_name");
    let countries: Vec<&str> = s
        .get("origin_country")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(Json::as_str).collect())
        .unwrap_or_default();
    Some(Series {
        id: s.get("id")?.as_u64()?,
        name: s.get("name")?.as_str()?.to_string(),
        year: year_of(s.get("first_air_date")),
        aka: (!original.is_empty()).then_some(original),
        note: countries.join(", "),
        renown: s.get("vote_count").and_then(Json::as_u64).unwrap_or(0),
    })
}

fn tvmaze_series(s: &Json) -> Option<Series> {
    // A series runs on a broadcaster or on a streaming service.
    let channel = s
        .get("network")
        .filter(|n| !n.is_null())
        .or_else(|| s.get("webChannel"));
    let note: Vec<String> = [
        channel.map(|c| str_of(c, "name")),
        channel
            .and_then(|c| c.get("country"))
            .map(|c| str_of(c, "code")),
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect();
    Some(Series {
        id: s.get("id")?.as_u64()?,
        name: s.get("name")?.as_str()?.to_string(),
        year: year_of(s.get("premiered")),
        aka: None,
        note: note.join(", "),
        renown: s.get("weight").and_then(Json::as_u64).unwrap_or(0),
    })
}

/// The errors of TheTVDB under a name of their own: another key is meant.
fn tvdb_error(e: Error) -> Error {
    if is_rejected(&e) {
        Error::Http("tvdb_key_rejected".into())
    } else {
        e
    }
}

/// TheTVDB names languages with three letters: `deu` for `de` or `de-CH`.
fn tvdb_language(language: &str) -> String {
    let short = language.split(['-', '_']).next().unwrap_or("");
    match short.to_lowercase().as_str() {
        "de" => "deu",
        "en" | "" => "eng",
        "fr" => "fra",
        "it" => "ita",
        "es" => "spa",
        "pt" => "por",
        "nl" => "nld",
        "da" => "dan",
        "sv" => "swe",
        "no" | "nb" => "nor",
        "fi" => "fin",
        "pl" => "pol",
        "cs" => "ces",
        "hu" => "hun",
        "tr" => "tur",
        "el" => "ell",
        "ru" => "rus",
        "uk" => "ukr",
        "ja" => "jpn",
        "ko" => "kor",
        "zh" => "zho",
        three if three.len() == 3 => return three.to_string(),
        _ => "eng",
    }
    .to_string()
}

/// A series from TheTVDB, as the search or its own page gives it. The name is
/// taken in the wanted language, then in English, then as the source has it.
fn tvdb_series(s: &Json, searched: &str, language: &str) -> Option<Series> {
    // The search writes the id as text and keeps a longer one in "id".
    let id = s.get("tvdb_id").or_else(|| s.get("id"))?;
    let id = id.as_u64().or_else(|| id.as_str()?.parse().ok())?;
    let year = year_of(s.get("year")).or_else(|| year_of(s.get("firstAired")));
    // Namesakes carry their year: "Doctor Who (2005)". It has its own field here.
    let plain = |name: &str| {
        year.and_then(|y| name.trim().strip_suffix(&format!("({y})")))
            .map(str::trim_end)
            .filter(|n| !n.is_empty())
            .unwrap_or(name.trim())
            .to_string()
    };
    // {"deu": "..."} in the search, [{"language": "deu", "name": "..."}] on the page.
    let mut translated: Vec<(String, String)> = Vec::new();
    if let Some(map) = s.get("translations").and_then(Json::as_object) {
        for (lang, name) in map {
            if let Some(name) = name.as_str() {
                translated.push((lang.clone(), plain(name)));
            }
        }
    }
    let on_page = s.pointer("/translations/nameTranslations");
    for entry in on_page.and_then(Json::as_array).into_iter().flatten() {
        // Other names are listed among the translations too.
        if entry.get("isAlias").and_then(Json::as_bool) != Some(true) {
            translated.push((str_of(entry, "language"), plain(&str_of(entry, "name"))));
        }
    }
    translated.retain(|(_, name)| !name.is_empty());
    let own = plain(s.get("name")?.as_str()?);
    let in_language = |lang: &str| {
        translated
            .iter()
            .find(|(l, _)| l == lang)
            .map(|(_, name)| name.clone())
    };
    let name = in_language(&tvdb_language(language))
        .or_else(|| in_language("eng"))
        .unwrap_or_else(|| own.clone());
    let aliases = s.get("aliases").and_then(Json::as_array);
    let aka = aliases
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().or_else(|| a.get("name")?.as_str()))
        .map(plain)
        .chain(translated.iter().map(|(_, name)| name.clone()))
        .chain([own])
        .filter(|other| *other != name)
        .max_by(|a, b| {
            similarity(a, searched)
                .partial_cmp(&similarity(b, searched))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    let network = Some(str_of(s, "network"))
        .filter(|n| !n.is_empty())
        .or_else(|| Some(str_of(s.get("originalNetwork")?, "name")))
        .unwrap_or_default();
    let country = [str_of(s, "country"), str_of(s, "originalCountry")]
        .into_iter()
        .find(|c| !c.is_empty())
        .unwrap_or_default()
        .to_uppercase();
    let note: Vec<String> = [network, country]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    Some(Series {
        id,
        name,
        year,
        aka,
        note: note.join(", "),
        renown: 0,
    })
}

fn results(json: &Json) -> &[Json] {
    json.get("results")
        .and_then(Json::as_array)
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}

fn str_of(json: &Json, key: &str) -> String {
    json.get(key)
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string()
}

fn year_of(date: Option<&Json>) -> Option<i32> {
    date?.as_str()?.get(..4)?.parse().ok()
}

/// How well a result fits: the similarity of the titles, with a bonus when the
/// year fits. A similarity below one half counts as none.
pub fn fit(similarity: f64, wanted: Option<i32>, year: Option<i32>) -> f64 {
    let bonus = match (wanted, year) {
        (Some(a), Some(b)) if a == b => 0.2,
        (Some(a), Some(b)) if (a - b).abs() == 1 => 0.1,
        _ => 0.0,
    };
    (if similarity >= 0.5 { similarity } else { 0.0 }) + bonus
}

/// Best match first: title similarity, with a bonus when the year fits.
/// The sort is stable, so the source's own order breaks ties. A similarity below
/// one half counts as none: among weak matches the source knows best, which keeps
/// "Amélie" ahead of "Inside the Making of Amélie" for the query "Amelie".
fn rank<T>(
    list: &mut [T],
    _title: &str,
    year: Option<i32>,
    score: impl Fn(&T) -> (f64, Option<i32>),
) {
    let total = |item: &T| {
        let (sim, item_year) = score(item);
        fit(sim, year, item_year)
    };
    list.sort_by(|a, b| {
        total(b)
            .partial_cmp(&total(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::sync::Mutex;

    /// Answers requests from a list of `(url fragment, json)` pairs and records the URLs.
    pub struct FakeHttp {
        pub routes: Vec<(&'static str, Json)>,
        pub calls: Mutex<Vec<String>>,
    }

    impl FakeHttp {
        pub fn new(routes: Vec<(&'static str, Json)>) -> Self {
            FakeHttp {
                routes,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl Http for FakeHttp {
        fn get(&self, url: &str, _bearer: Option<&str>) -> Result<Json, Error> {
            self.calls.lock().unwrap().push(url.to_string());
            self.routes
                .iter()
                .find(|(frag, _)| url.contains(frag))
                .map(|(_, json)| json.clone())
                .ok_or_else(|| Error::Http("not_found".into()))
        }

        /// Records what was sent behind the URL.
        fn post(&self, url: &str, body: &Json) -> Result<Json, Error> {
            self.get(&format!("{url} {body}"), None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeHttp;
    use super::*;
    use serde_json::json;

    #[test]
    fn movie_search_prefers_matching_year() {
        let http = FakeHttp::new(vec![(
            "/search/movie",
            json!({"results": [
                {"id": 1, "title": "Dune", "original_title": "Dune", "release_date": "1984-12-14"},
                {"id": 2, "title": "Dune", "original_title": "Dune", "release_date": "2021-09-15"}
            ]}),
        )]);
        let lookup = Lookup {
            http: &http,
            source: Source::Tmdb,
            api_key: Some("abc".into()),
            tvdb_pin: None,
            language: "de".into(),
        };
        let found = lookup.search_movie("Dune", Some(2021)).unwrap();
        assert_eq!(found[0].id, 2);
        let url = http.calls.lock().unwrap()[0].clone();
        assert!(
            url.contains("language=de") && url.contains("api_key=abc") && url.contains("year=2021")
        );
    }

    #[test]
    fn tmdb_without_key_is_a_clear_error() {
        let http = FakeHttp::new(vec![]);
        let lookup = Lookup {
            http: &http,
            source: Source::Tmdb,
            api_key: None,
            tvdb_pin: None,
            language: "en".into(),
        };
        assert!(matches!(
            lookup.search_movie("Dune", None),
            Err(Error::MissingApiKey)
        ));
        assert!(http.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn tvmaze_series_and_episodes() {
        let http = FakeHttp::new(vec![
            (
                "/search/shows",
                json!([
                    {"show": {"id": 9, "name": "Dark Matter", "premiered": "2015-06-12"}},
                    {"show": {"id": 7, "name": "Dark", "premiered": "2017-12-01"}}
                ]),
            ),
            (
                "/shows/7/episodes",
                json!([
                    {"season": 1, "number": 1, "name": "Secrets", "airdate": "2017-12-01"},
                    {"season": 1, "number": 2, "name": "Lies", "airdate": "2017-12-01"}
                ]),
            ),
        ]);
        let lookup = Lookup {
            http: &http,
            source: Source::Tvmaze,
            api_key: None,
            tvdb_pin: None,
            language: "en".into(),
        };
        let series = lookup.search_series("dark", None).unwrap();
        assert_eq!(series[0].id, 7);
        let eps = lookup.episodes(7, &[1]).unwrap();
        assert_eq!(eps[1].title, "Lies");
    }

    fn tvdb<'a>(http: &'a dyn Http, key: Option<&str>, pin: Option<&str>) -> Lookup<'a> {
        Lookup {
            http,
            source: Source::Tvdb,
            api_key: key.map(String::from),
            tvdb_pin: pin.map(String::from),
            language: "de-CH".into(),
        }
    }

    fn token() -> (&'static str, Json) {
        ("/v4/login", json!({"data": {"token": "t"}}))
    }

    #[test]
    fn tvdb_names_come_in_the_wanted_language() {
        let http = FakeHttp::new(vec![
            token(),
            (
                "/search?query=Haus%20des%20Geldes&type=series",
                json!({"data": [
                    {"id": "series-1", "tvdb_id": "1", "name": "Haus", "year": "2010"},
                    {"id": "series-327417", "tvdb_id": "327417", "name": "La casa de papel",
                     "year": "2017", "country": "esp", "network": "Antena 3",
                     "aliases": ["Money Heist"],
                     "translations": {"deu": "Haus des Geldes", "eng": "Money Heist"}}
                ]}),
            ),
        ]);
        let found = tvdb(&http, Some("key"), Some("pin"))
            .search_series("Haus des Geldes", None)
            .unwrap();
        assert_eq!(found[0].id, 327417);
        assert_eq!(found[0].name, "Haus des Geldes");
        assert_eq!(found[0].year, Some(2017));
        assert_eq!(found[0].note, "Antena 3, ESP");
        let login = http.calls.lock().unwrap()[0].clone();
        assert!(login.contains(r#""apikey":"key""#) && login.contains(r#""pin":"pin""#));
    }

    #[test]
    fn tvdb_year_is_not_part_of_the_name() {
        let http = FakeHttp::new(vec![
            token(),
            (
                "/series/78804/extended",
                json!({"data": {"id": 78804, "name": "Doctor Who (2005)", "year": "2005",
                "originalCountry": "gbr", "aliases": [{"language": "eng", "name": "Dr Who"}],
                "translations": {"nameTranslations": [
                    {"language": "deu", "name": "Der Doktor", "isAlias": true},
                    {"language": "eng", "name": "Doctor Who (2005)"}
                ]}}}),
            ),
        ]);
        let series = tvdb(&http, Some("key"), None).series(78804).unwrap();
        assert_eq!(series.name, "Doctor Who");
        assert_eq!(series.year, Some(2005));
        assert_eq!(series.note, "GBR");
        assert!(!http.calls.lock().unwrap()[0].contains("pin"));
    }

    #[test]
    fn tvdb_episodes_span_pages_and_fall_back_to_english() {
        let http = FakeHttp::new(vec![
            token(),
            (
                "/series/7/episodes/default/deu?page=0",
                json!({"data": {"episodes": [
                    {"seasonNumber": 1, "number": 1, "name": "Geheimnisse", "aired": "2017-12-01"}
                ]}, "links": {"next": "https://api4.thetvdb.com/v4/next"}}),
            ),
            (
                "/series/7/episodes/default/deu?page=1",
                json!({"data": {"episodes": [
                    {"seasonNumber": 1, "number": 2, "name": null, "aired": "2017-12-01"}
                ]}, "links": {"next": null}}),
            ),
            (
                "/series/7/episodes/default/eng?page=0",
                json!({"data": {"episodes": [
                    {"seasonNumber": 1, "number": 1, "name": "Secrets"},
                    {"seasonNumber": 1, "number": 2, "name": "Lies"}
                ]}, "links": {"next": null}}),
            ),
        ]);
        let list = tvdb(&http, Some("key"), None).all_episodes(7).unwrap();
        let titles: Vec<&str> = list.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["Geheimnisse", "Lies"]);
        assert_eq!(list[1].airdate.as_deref(), Some("2017-12-01"));
        // Nothing is missing any more, so the original is not asked for.
        let calls = http.calls.lock().unwrap();
        assert!(!calls.iter().any(|url| url.contains("/default?")));
    }

    #[test]
    fn tvdb_without_key_is_a_clear_error() {
        let http = FakeHttp::new(vec![]);
        let answer = tvdb(&http, Some(" "), None).search_series("Dark", None);
        assert!(matches!(answer, Err(Error::Unsupported(code)) if code == "missing_tvdb_key"));
        assert!(http.calls.lock().unwrap().is_empty());
    }

    /// Hands out numbered tokens and takes only the one in `valid`.
    struct Tokens {
        handed: std::sync::Mutex<u32>,
        valid: std::sync::Mutex<u32>,
    }

    impl Http for Tokens {
        fn get(&self, _url: &str, bearer: Option<&str>) -> Result<Json, Error> {
            if bearer == Some(self.valid.lock().unwrap().to_string().as_str()) {
                Ok(json!({"data": []}))
            } else {
                Err(Error::Http("api_key_rejected".into()))
            }
        }

        fn post(&self, _url: &str, _body: &Json) -> Result<Json, Error> {
            let mut handed = self.handed.lock().unwrap();
            *handed += 1;
            Ok(json!({"data": {"token": handed.to_string()}}))
        }
    }

    #[test]
    fn tvdb_token_is_kept_and_renewed_when_it_runs_out() {
        let http = CachedHttp::new(Tokens {
            handed: Default::default(),
            valid: std::sync::Mutex::new(1),
        });
        let lookup = tvdb(&http, Some("key"), None);
        lookup.search_series("Dark", None).unwrap();
        lookup.search_series("Lost", None).unwrap();
        assert_eq!(*http.inner.handed.lock().unwrap(), 1);
        *http.inner.valid.lock().unwrap() = 2;
        lookup.search_series("Heroes", None).unwrap();
        assert_eq!(*http.inner.handed.lock().unwrap(), 2);
        // One that is never taken is reported, not asked for again and again.
        *http.inner.valid.lock().unwrap() = 99;
        let answer = lookup.search_series("Firefly", None);
        assert!(matches!(answer, Err(Error::Http(code)) if code == "tvdb_key_rejected"));
    }

    #[test]
    fn encodes_query_text() {
        assert_eq!(encode("Zürich & co"), "Z%C3%BCrich%20%26%20co");
    }
}
