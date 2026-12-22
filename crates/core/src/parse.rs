//! Reads title, year, season and episode out of a file name.

use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedName {
    /// Empty when the name holds no title, e.g. "E02" or "(2010)".
    pub title: String,
    pub year: Option<i32>,
    /// Missing when the name gives only an episode, e.g. "E02" or "Folge 3".
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// Last episode when a file holds several, e.g. S01E01-E02.
    pub episode_end: Option<u32>,
    /// A number without season, e.g. "One Piece - 1071" or "Game of Thrones - 301".
    /// Whether it counts all episodes or holds season and episode is decided
    /// against the episode list. Series names only.
    pub number: Option<u32>,
    /// Day of broadcast as `YYYY-MM-DD`, e.g. "The.Daily.Show.2024.03.15". Series names only.
    pub airdate: Option<String>,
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

static AIR_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b((?:19|20)\d{2})[ ._-](0[1-9]|1[0-2])[ ._-](0[1-9]|[12]\d|3[01])\b").unwrap()
});
static BARE_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s-\s(\d{1,4})(?:v\d)?(?:\s|-|$)").unwrap());

/// Drops bracketed parts and turns underscores into spaces. `\b` counts an
/// underscore as a letter, so "s01e02_t05" would hide the episode.
fn without_brackets(stem: &str) -> String {
    BRACKETS.replace_all(stem, " ").replace('_', " ")
}

/// Parses the stem of a series file. Beyond [`parse_name`] it understands names
/// without season and episode marker: a day of broadcast, or a bare number after
/// a dash. Films must not be read this way: "Rocky - 4" is a title.
pub fn parse_series_name(stem: &str) -> ParsedName {
    let mut parsed = parse_name(stem);
    if parsed.episode.is_some() {
        return parsed;
    }
    let cleaned = without_brackets(stem);
    if let Some(c) = AIR_DATE.captures(&cleaned) {
        parsed.airdate = Some(format!("{}-{}-{}", &c[1], &c[2], &c[3]));
        parsed.title = tidy_title(&cleaned[..c.get(0).unwrap().start()]);
        parsed.year = None;
        return parsed;
    }
    if let Some(c) = BARE_NUMBER.captures(&cleaned) {
        let number: u32 = c[1].parse().unwrap_or(0);
        // A four-digit number in this range is a year, not an episode.
        if number > 0 && !(1900..=2099).contains(&number) {
            let head = parse_name(&cleaned[..c.get(0).unwrap().start()]);
            parsed.number = Some(number);
            parsed.title = head.title;
            parsed.year = head.year;
        }
    }
    parsed
}

/// Parses a file stem (name without extension).
pub fn parse_name(stem: &str) -> ParsedName {
    let cleaned = without_brackets(stem);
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
    parsed
}

/// Turns separators into spaces and trims the result.
pub fn tidy_title(raw: &str) -> String {
    // Dots and underscores are separators.
    let spaced: String = raw.replace(['_', '.'], " ");
    let spaced = spaced.replace(['(', ')'], " ");
    // Single letters in a row are an abbreviation: "S.H.I.E.L.D" becomes
    // "SHIELD", which the sources find; "S H I E L D" they do not.
    let mut words: Vec<String> = Vec::new();
    let mut in_abbreviation = false;
    for word in spaced.split_whitespace() {
        let letter = word.chars().count() == 1 && word.chars().all(char::is_alphabetic);
        match words.last_mut() {
            Some(last) if letter && in_abbreviation => last.push_str(word),
            _ => words.push(word.to_string()),
        }
        in_abbreviation = letter;
    }
    words
        .join(" ")
        .trim_matches(|c: char| c == '-' || c == ' ' || c == ',')
        .to_string()
}

/// Lower-case letters and digits only; used to compare titles.
/// Letters of other scripts are kept, so "Ситуация 202" does not shrink to "202".
pub fn normalize(text: &str) -> String {
    fold(text).chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Lower case without accents. Unlike the `ascii` filter this keeps letters that
/// have no plain form, such as Cyrillic or Japanese ones.
fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.to_lowercase().chars() {
        let plain = match c {
            'ā' | 'ă' | 'ą' => 'a',
            'ć' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'ē' | 'ě' | 'ę' | 'ė' => 'e',
            'ğ' => 'g',
            'ī' | 'ı' | 'į' => 'i',
            'ł' | 'ľ' => 'l',
            'ń' | 'ň' => 'n',
            'ō' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'š' | 'ş' | 'ș' => 's',
            'ť' | 'ț' => 't',
            'ū' | 'ů' | 'ű' | 'ų' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            _ => {
                let mut buf = [0u8; 4];
                let ascii = crate::template::to_ascii(c.encode_utf8(&mut buf));
                if ascii.is_empty() {
                    out.push(c);
                } else {
                    out.push_str(&ascii);
                }
                continue;
            }
        };
        out.push(plain);
    }
    out
}

fn words(text: &str) -> Vec<String> {
    fold(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

/// True when every word of the shorter title occurs in the longer one, e.g.
/// "Leon The Professional" and "Léon". One- and two-letter titles never count.
pub fn title_within(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let (short, long) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    short.iter().any(|w| w.chars().count() >= 3) && short.iter().all(|w| long.contains(w))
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

    #[test]
    fn titles_in_other_scripts_are_not_reduced_to_their_digits() {
        assert!(similarity("Ситуация 202", "E02") < 0.3);
        assert!(similarity("ストリートファイターII MOVIE", "movie") < 0.5);
        assert!(similarity("Shōgun", "Shogun") > 0.99);
    }

    #[test]
    fn a_title_can_lie_within_a_longer_one() {
        assert!(title_within("Leon The Professional", "Léon"));
        assert!(title_within("Die fabelhafte Welt der Amélie", "Amelie"));
        assert!(title_within("Star Wars Episode IV A New Hope", "Star Wars"));
        assert!(!title_within("It", "It Follows"));
        assert!(!title_within("Dark Matter", "Dark City"));
        assert!(!title_within("", "Dune"));
    }

    #[test]
    fn single_letters_in_a_row_are_joined() {
        assert_eq!(tidy_title("S.W.A.T."), "SWAT");
        assert_eq!(
            tidy_title("Marvels.Agents.of.S.H.I.E.L.D"),
            "Marvels Agents of SHIELD"
        );
        // One letter alone is a word.
        assert_eq!(tidy_title("2001.A.Space.Odyssey"), "2001 A Space Odyssey");
        assert_eq!(tidy_title("I.Robot"), "I Robot");
        assert_eq!(tidy_title("Fast.X"), "Fast X");
    }

    #[test]
    fn a_name_without_title_or_season_says_so() {
        let p = parse_name("E02");
        assert_eq!((p.title.as_str(), p.season, p.episode), ("", None, Some(2)));
        let p = parse_name("(2010)");
        assert_eq!((p.title.as_str(), p.year), ("", Some(2010)));
        let p = parse_name("Tatort Folge 12");
        assert_eq!(
            (p.title.as_str(), p.season, p.episode),
            ("Tatort", None, Some(12))
        );
    }

    /// Names from the field test of version 0.1: (stem, title, year, season, episode).
    type Case = (
        &'static str,
        &'static str,
        Option<i32>,
        Option<u32>,
        Option<u32>,
    );

    fn check(cases: &[Case]) {
        for (stem, title, year, season, episode) in cases {
            let p = parse_name(stem);
            assert_eq!(
                (p.title.as_str(), p.year, p.season, p.episode),
                (*title, *year, *season, *episode),
                "{stem}"
            );
        }
    }

    #[test]
    fn field_test_series_names() {
        check(&[
            ("Dark.S01E03.German.1080p.WEB.x264-GRP", "Dark", None, Some(1), Some(3)),
            ("dark.s02e01", "dark", None, Some(2), Some(1)),
            ("Dark.S01E03", "Dark", None, Some(1), Some(3)),
            ("Breaking Bad - 2x05 - Breakage", "Breaking Bad", None, Some(2), Some(5)),
            ("The.Office.US.S03E01.720p", "The Office US", None, Some(3), Some(1)),
            ("The Office (US) - S03E02", "The Office US", None, Some(3), Some(2)),
            ("Doctor.Who.2005.S04E10.Midnight", "Doctor Who", Some(2005), Some(4), Some(10)),
            ("Doctor Who (1963) S01E01", "Doctor Who", Some(1963), Some(1), Some(1)),
            ("Doctor.Who.2005.S00E01", "Doctor Who", Some(2005), Some(0), Some(1)),
            ("House.of.the.Dragon.S02E01E02", "House of the Dragon", None, Some(2), Some(1)),
            ("Friends.S01E01-E02", "Friends", None, Some(1), Some(1)),
            (
                "Stranger.Things.S04E09.Chapter.Nine.The.Piggyback.2160p.NF.WEB-DL.DDP5.1.Atmos.HDR.H.265",
                "Stranger Things",
                None,
                Some(4),
                Some(9),
            ),
            ("S.W.A.T.2017.S05E03", "SWAT", Some(2017), Some(5), Some(3)),
            ("Mr. Robot S01E01 eps1.0_hellofriend.mov", "Mr Robot", None, Some(1), Some(1)),
            ("9-1-1.S07E01", "9-1-1", None, Some(7), Some(1)),
            ("24.S01E01", "24", None, Some(1), Some(1)),
            ("The.100.S02E05", "The 100", None, Some(2), Some(5)),
            (
                "Marvels.Agents.of.S.H.I.E.L.D.S01E01",
                "Marvels Agents of SHIELD",
                None,
                Some(1),
                Some(1),
            ),
            ("Babylon Berlin Staffel 2 Folge 3", "Babylon Berlin", None, Some(2), Some(3)),
            ("Das Boot (2018) - S01E01 - Neue Wege", "Das Boot", Some(2018), Some(1), Some(1)),
            (
                "Better.Call.Saul.S06E13.Saul.Gone.German.DL.1080p",
                "Better Call Saul",
                None,
                Some(6),
                Some(13),
            ),
            (
                "The.Mandalorian.S02E08.Chapter.16.The.Rescue",
                "The Mandalorian",
                None,
                Some(2),
                Some(8),
            ),
            ("Shogun.2024.S01E01", "Shogun", Some(2024), Some(1), Some(1)),
            ("Shōgun S01E02", "Shōgun", None, Some(1), Some(2)),
            ("Haus des Geldes S01E01", "Haus des Geldes", None, Some(1), Some(1)),
            ("Die Simpsons S05E02", "Die Simpsons", None, Some(5), Some(2)),
            ("Law.and.Order.SVU.S10E01", "Law and Order SVU", None, Some(10), Some(1)),
            (
                "Its.Always.Sunny.in.Philadelphia.S01E01",
                "Its Always Sunny in Philadelphia",
                None,
                Some(1),
                Some(1),
            ),
            ("Sherlock.S02E03", "Sherlock", None, Some(2), Some(3)),
            ("Fargo.S05E01", "Fargo", None, Some(5), Some(1)),
            (
                "The.Last.of.Us.S01E01.When.Youre.Lost.in.the.Darkness",
                "The Last of Us",
                None,
                Some(1),
                Some(1),
            ),
        ]);
        assert_eq!(
            parse_name("House.of.the.Dragon.S02E01E02").episode_end,
            Some(2)
        );
        assert_eq!(parse_name("Friends.S01E01-E02").episode_end, Some(2));
    }

    #[test]
    fn field_test_movie_names() {
        check(&[
            (
                "The.Matrix.1999.1080p.BluRay.x264-GRP",
                "The Matrix",
                Some(1999),
                None,
                None,
            ),
            ("The.Matrix.1998", "The Matrix", Some(1998), None, None),
            ("Matrix", "Matrix", None, None, None),
            ("Dune.2021.2160p.UHD", "Dune", Some(2021), None, None),
            ("Dune.1984", "Dune", Some(1984), None, None),
            ("Dune", "Dune", None, None, None),
            (
                "Der.Pate.1972.German.1080p",
                "Der Pate",
                Some(1972),
                None,
                None,
            ),
            (
                "Das Leben der Anderen (2006)",
                "Das Leben der Anderen",
                Some(2006),
                None,
                None,
            ),
            (
                "Ziemlich beste Freunde",
                "Ziemlich beste Freunde",
                None,
                None,
                None,
            ),
            (
                "Blade.Runner.2049.2017",
                "Blade Runner 2049",
                Some(2017),
                None,
                None,
            ),
            (
                "2001.A.Space.Odyssey.1968",
                "2001 A Space Odyssey",
                Some(1968),
                None,
                None,
            ),
            ("1917.2019.German.DL.1080p", "1917", Some(2019), None, None),
            ("2012.2009", "2012", Some(2009), None, None),
            ("Se7en.1995", "Se7en", Some(1995), None, None),
            (
                "The.Lord.of.the.Rings.The.Fellowship.of.the.Ring.2001.EXTENDED.1080p",
                "The Lord of the Rings The Fellowship of the Ring",
                Some(2001),
                None,
                None,
            ),
            (
                "Der Herr der Ringe - Die Gefährten (2001)",
                "Der Herr der Ringe - Die Gefährten",
                Some(2001),
                None,
                None,
            ),
            (
                "Spider-Man.No.Way.Home.2021",
                "Spider-Man No Way Home",
                Some(2021),
                None,
                None,
            ),
            ("Amelie.2001", "Amelie", Some(2001), None, None),
            (
                "Leon.The.Professional.1994",
                "Leon The Professional",
                Some(1994),
                None,
                None,
            ),
            (
                "Star.Wars.Episode.IV.A.New.Hope.1977",
                "Star Wars Episode IV A New Hope",
                Some(1977),
                None,
                None,
            ),
            (
                "Mission.Impossible.Dead.Reckoning.Part.One.2023",
                "Mission Impossible Dead Reckoning Part One",
                Some(2023),
                None,
                None,
            ),
            ("Alien.1979.Directors.Cut", "Alien", Some(1979), None, None),
            ("Aliens.1986", "Aliens", Some(1986), None, None),
            ("It.2017", "It", Some(2017), None, None),
            ("Her.2013", "Her", Some(2013), None, None),
            ("Up.2009", "Up", Some(2009), None, None),
            ("Halloween.1978", "Halloween", Some(1978), None, None),
            (
                "Oppenheimer.2023.IMAX.2160p",
                "Oppenheimer",
                Some(2023),
                None,
                None,
            ),
            (
                "Parasite.2019.KOREAN.1080p",
                "Parasite",
                Some(2019),
                None,
                None,
            ),
            (
                "Chihiros Reise ins Zauberland",
                "Chihiros Reise ins Zauberland",
                None,
                None,
                None,
            ),
            ("WALL-E (2008)", "WALL-E", Some(2008), None, None),
            ("Fast.X.2023", "Fast X", Some(2023), None, None),
            (
                "Oceans.Eleven.2001",
                "Oceans Eleven",
                Some(2001),
                None,
                None,
            ),
            (
                "Knives.Out.2019.1080p.WEB-DL.DD5.1.H264-FGT",
                "Knives Out",
                Some(2019),
                None,
                None,
            ),
            (
                "Top.Gun.Maverick.2022",
                "Top Gun Maverick",
                Some(2022),
                None,
                None,
            ),
            (
                "Everything.Everywhere.All.at.Once.2022",
                "Everything Everywhere All at Once",
                Some(2022),
                None,
                None,
            ),
            (
                "[1080p] Interstellar (2014) [YTS]",
                "Interstellar",
                Some(2014),
                None,
                None,
            ),
            (
                "Stirb langsam (1988)",
                "Stirb langsam",
                Some(1988),
                None,
                None,
            ),
            ("Batman.1989", "Batman", Some(1989), None, None),
            ("The.Batman.2022", "The Batman", Some(2022), None, None),
            ("Heat", "Heat", None, None, None),
            ("movie", "movie", None, None, None),
            ("Star Wars Episode 4", "Star Wars", None, None, Some(4)),
        ]);
    }

    #[test]
    fn underscores_separate_like_spaces() {
        check(&[
            (
                "Doctor Who 2005 s00e02_t02",
                "Doctor Who",
                Some(2005),
                Some(0),
                Some(2),
            ),
            (
                "Doctor Who 2005 s01e05_t00",
                "Doctor Who",
                Some(2005),
                Some(1),
                Some(5),
            ),
            (
                "Doctor_Who_2005_s01e02_Title",
                "Doctor Who",
                Some(2005),
                Some(1),
                Some(2),
            ),
            (
                "Breaking_Bad_2x05_Breakage",
                "Breaking Bad",
                None,
                Some(2),
                Some(5),
            ),
            ("Tatort_Folge_12_t01", "Tatort", None, None, Some(12)),
            (
                "The_Matrix_1999_1080p_BluRay",
                "The Matrix",
                Some(1999),
                None,
                None,
            ),
        ]);
        assert_eq!(parse_name("Friends_S01E01_E02_t03").episode_end, Some(2));
        let p = parse_series_name("One_Piece_-_1071_t01");
        assert_eq!((p.title.as_str(), p.number), ("One Piece", Some(1071)));
        let p = parse_series_name("The_Daily_Show_2024_03_15_Guest");
        assert_eq!(p.airdate.as_deref(), Some("2024-03-15"));
    }

    #[test]
    fn series_names_without_season_and_episode_marker() {
        let p = parse_series_name("Game of Thrones - 301 - Valar Dohaerys");
        assert_eq!(
            (p.title.as_str(), p.number, p.episode),
            ("Game of Thrones", Some(301), None)
        );
        let p = parse_series_name("One Piece - 1071 [1080p]");
        assert_eq!((p.title.as_str(), p.number), ("One Piece", Some(1071)));
        let p = parse_series_name("[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234]");
        assert_eq!(
            (p.title.as_str(), p.number),
            ("Sousou no Frieren", Some(12))
        );
        let p = parse_series_name("[Group] Show (2019) - 07v2 [720p]");
        assert_eq!(
            (p.title.as_str(), p.year, p.number),
            ("Show", Some(2019), Some(7))
        );
        let p = parse_series_name("The.Daily.Show.2024.03.15.Guest.Name.720p");
        assert_eq!(
            (p.title.as_str(), p.year, p.airdate.as_deref(), p.number),
            ("The Daily Show", None, Some("2024-03-15"), None)
        );
        // A marker wins, a year is no episode, and films are left alone.
        let p = parse_series_name("Dark - S01E03 - 12");
        assert_eq!((p.episode, p.number), (Some(3), None));
        let p = parse_series_name("Chernobyl - 2019");
        assert_eq!(
            (p.title.as_str(), p.year, p.number),
            ("Chernobyl", Some(2019), None)
        );
        let p = parse_name("Rocky - 4");
        assert_eq!((p.title.as_str(), p.number), ("Rocky - 4", None));
    }
}
