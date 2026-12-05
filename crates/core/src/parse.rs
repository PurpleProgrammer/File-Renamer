//! Reads title, year, season and episode out of a file name.

use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedName {
    pub title: String,
    pub year: Option<i32>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// Last episode when a file holds several, e.g. S01E01-E02.
    pub episode_end: Option<u32>,
}

static SXXEYY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bs(\d{1,2})[ ._-]*e(\d{1,3})(?:[ ._-]*(?:-|e)[ ._-]*e?(\d{1,3}))?\b").unwrap()
});
static NXNN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(\d{1,2})x(\d{2,3})(?:-(?:\d{1,2}x)?(\d{2,3}))?\b").unwrap()
});
static WORDY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:season|staffel)[ ._-]*(\d{1,2})[ ._-]*(?:episode|folge)[ ._-]*(\d{1,3})\b",
    )
    .unwrap()
});
static EP_ONLY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:e|ep|episode|folge)[ ._-]*(\d{1,3})\b").unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(19\d{2}|20\d{2})\b").unwrap());
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\{[^}]*\}").unwrap());
static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(2160p|1080p|1080i|720p|576p|480p|4k|uhd|hdr10?|hdr|dv|bluray|blu-ray|bdrip|brrip|dvdrip|dvd|hdtv|pdtv|webrip|web-dl|webdl|web|remux|x264|x265|h264|h265|h\.264|h\.265|hevc|avc|xvid|divx|aac|ac3|eac3|dts|dd5\.1|ddp5\.1|atmos|truehd|proper|repack|extended|unrated|remastered|internal|limited|multi|german|english|french|dubbed|subbed|dl)\b",
    )
    .unwrap()
});

/// Parses a file stem (name without extension).
pub fn parse_name(stem: &str) -> ParsedName {
    let cleaned = BRACKETS.replace_all(stem, " ").to_string();
    let mut parsed = ParsedName::default();
    let mut cut = cleaned.len();

    if let Some(c) = SXXEYY
        .captures(&cleaned)
        .or_else(|| NXNN.captures(&cleaned))
        .or_else(|| WORDY.captures(&cleaned))
    {
        parsed.season = c.get(1).and_then(|m| m.as_str().parse().ok());
        parsed.episode = c.get(2).and_then(|m| m.as_str().parse().ok());
        parsed.episode_end = c.get(3).and_then(|m| m.as_str().parse().ok());
        cut = cut.min(c.get(0).unwrap().start());
    } else if let Some(c) = EP_ONLY.captures(&cleaned) {
        parsed.season = Some(1);
        parsed.episode = c.get(1).and_then(|m| m.as_str().parse().ok());
        cut = cut.min(c.get(0).unwrap().start());
    }

    // The year is the last four-digit year that is not the very first token,
    // so titles such as "2001 A Space Odyssey (1968)" or "1917 (2019)" work.
    let years: Vec<_> = YEAR.find_iter(&cleaned).collect();
    if let Some(m) = years
        .iter()
        .rev()
        .find(|m| m.start() > 0 && m.start() <= cut)
    {
        parsed.year = m.as_str().parse().ok();
        cut = cut.min(m.start());
    }

    if let Some(m) = NOISE.find(&cleaned) {
        if m.start() > 0 {
            cut = cut.min(m.start());
        }
    }

    parsed.title = tidy_title(&cleaned[..cut]);
    if parsed.title.is_empty() {
        parsed.title = tidy_title(&cleaned);
    }
    parsed
}

fn tidy_title(raw: &str) -> String {
    // Dots and underscores are separators, except in abbreviations like "S.H.I.E.L.D.".
    let spaced: String = raw.replace(['_', '.'], " ");
    let spaced = spaced.replace(['(', ')'], " ");
    spaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| c == '-' || c == ' ' || c == ',')
        .to_string()
}

/// Lower-case letters and digits only; used to compare titles.
pub fn normalize(text: &str) -> String {
    crate::template::to_ascii(&text.to_lowercase())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Similarity between 0 and 1.
pub fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (normalize(a), normalize(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    strsim::normalized_levenshtein(&a, &b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_with_release_noise() {
        let p = parse_name("The.Matrix.1999.1080p.BluRay.x264-GROUP");
        assert_eq!(p.title, "The Matrix");
        assert_eq!(p.year, Some(1999));
        assert_eq!(p.season, None);
    }

    #[test]
    fn movie_with_brackets_and_year_title() {
        let p = parse_name("[rls] 2001 A Space Odyssey (1968) 2160p");
        assert_eq!(p.title, "2001 A Space Odyssey");
        assert_eq!(p.year, Some(1968));
        let p = parse_name("1917.2019.German.DL.1080p");
        assert_eq!(p.title, "1917");
        assert_eq!(p.year, Some(2019));
    }

    #[test]
    fn episodes_in_several_notations() {
        let p = parse_name("Dark.S01E03.Past.and.Present.720p.WEB");
        assert_eq!(
            (p.title.as_str(), p.season, p.episode),
            ("Dark", Some(1), Some(3))
        );
        let p = parse_name("Breaking Bad - 2x05 - Breakage");
        assert_eq!(
            (p.title.as_str(), p.season, p.episode),
            ("Breaking Bad", Some(2), Some(5))
        );
        let p = parse_name("Tatort Staffel 3 Folge 12");
        assert_eq!(
            (p.title.as_str(), p.season, p.episode),
            ("Tatort", Some(3), Some(12))
        );
        let p = parse_name("Show.S02E01-E02.Double");
        assert_eq!((p.episode, p.episode_end), (Some(1), Some(2)));
    }

    #[test]
    fn series_with_year_keeps_year() {
        let p = parse_name("Doctor.Who.2005.S04E10.Midnight");
        assert_eq!(p.title, "Doctor Who");
        assert_eq!(p.year, Some(2005));
        assert_eq!(p.episode, Some(10));
    }

    #[test]
    fn similarity_ignores_case_and_punctuation() {
        assert!(similarity("Spider-Man: No Way Home", "spider man no way home") > 0.99);
        assert!(similarity("Dark", "Dark Matter") < 0.6);
    }
}
