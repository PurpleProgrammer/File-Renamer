//! Online lookups for movies and series.
//!
//! Two sources are supported: TMDb (movies and series, needs the user's own API key)
//! and TVmaze (series only, no key).

use crate::parse::similarity;
use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// Minimal HTTP interface so lookups can be tested without a network.
pub trait Http: Send + Sync {
    fn get(&self, url: &str, bearer: Option<&str>) -> Result<Json, Error>;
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
        match req.call() {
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
}

/// Remembers successful answers, so editing a template does not ask the source again.
#[derive(Default)]
pub struct CachedHttp<H: Http> {
    inner: H,
    cache: std::sync::Mutex<std::collections::HashMap<String, Json>>,
}

impl<H: Http> CachedHttp<H> {
    pub fn new(inner: H) -> Self {
        CachedHttp {
            inner,
            cache: Default::default(),
        }
    }

    pub fn clear(&self) {
        self.cache.lock().unwrap().clear();
    }
}

impl<H: Http> Http for CachedHttp<H> {
    fn get(&self, url: &str, bearer: Option<&str>) -> Result<Json, Error> {
        if let Some(hit) = self.cache.lock().unwrap().get(url) {
            return Ok(hit.clone());
        }
        let json = self.inner.get(url, bearer)?;
        self.cache
            .lock()
            .unwrap()
            .insert(url.to_string(), json.clone());
        Ok(json)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Tmdb,
    Tvmaze,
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
    /// TMDb, the weight from 0 to 100 at TVmaze.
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
    /// Language code such as `de` or `en-US`; used by TMDb.
    pub language: String,
}

const TMDB: &str = "https://api.themoviedb.org/3";
const TVMAZE: &str = "https://api.tvmaze.com";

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
            Source::Tvmaze => self.episodes(series_id, &[]),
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

    /// Episodes of the given seasons. TVmaze always returns the whole series.
    pub fn episodes(&self, series_id: u64, seasons: &[u32]) -> Result<Vec<Episode>, Error> {
        match self.source {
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
            language: "en".into(),
        };
        let series = lookup.search_series("dark", None).unwrap();
        assert_eq!(series[0].id, 7);
        let eps = lookup.episodes(7, &[1]).unwrap();
        assert_eq!(eps[1].title, "Lies");
    }

    #[test]
    fn encodes_query_text() {
        assert_eq!(encode("Zürich & co"), "Z%C3%BCrich%20%26%20co");
    }
}
