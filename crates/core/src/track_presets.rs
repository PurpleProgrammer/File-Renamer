//! Saved arrangements of tracks that go by language instead of position.
//!
//! A preset says, for audio and for subtitles, which tracks are wanted in
//! which order: "German first, then English; German subtitles forced". Each
//! file is arranged on its own, so a preset also fits files whose tracks
//! differ a little, such as an episode with an extra commentary track or one
//! without English sound.
//!
//! Presets are kept in the settings, so the app and the command line share them.

use crate::tracks::{Kind, Track, Wanted};
use serde::{Deserialize, Serialize};
use std::fmt;

/// What becomes of the tracks of a kind that no rule names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Others {
    /// They stay, after the tracks the rules name, in the order they had.
    #[default]
    Keep,
    /// They are removed.
    Drop,
}

/// Which tracks of a kind a rule takes, and what it does with them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// The language, e.g. "de" or "de-CH"; "de" takes "de-CH" too. Empty
    /// takes every language.
    pub language: String,
    /// Part of the track's name, e.g. "Kommentar"; case does not matter.
    /// Empty takes every name.
    pub contains: String,
    /// The first track this rule takes becomes the kind's default track.
    pub default: bool,
    /// The tracks this rule takes are marked as forced (subtitles).
    pub forced: bool,
    /// The tracks this rule takes are removed.
    pub drop: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub name: String,
    /// Audio rules; the tracks they take come in this order.
    pub audio: Vec<Rule>,
    pub subtitles: Vec<Rule>,
    pub other_audio: Others,
    pub other_subtitles: Others,
}

/// A rule that found no track in a file: the file lacks that language.
/// Rules that remove tracks are never missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Missing {
    pub kind: Kind,
    pub rule: String,
}

/// How a preset arranges one file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    /// Every track of the file, in the new order.
    pub layout: Vec<Wanted>,
    /// Rules that found nothing; the file is arranged without them.
    pub missing: Vec<Missing>,
}

/// ISO 639-2 codes, as older files carry them, and the short codes they stand for.
const LONG_CODES: &[(&str, &str)] = &[
    ("ger", "de"),
    ("deu", "de"),
    ("gsw", "de"),
    ("eng", "en"),
    ("fre", "fr"),
    ("fra", "fr"),
    ("ita", "it"),
    ("spa", "es"),
    ("por", "pt"),
    ("dut", "nl"),
    ("nld", "nl"),
    ("jpn", "ja"),
    ("kor", "ko"),
    ("chi", "zh"),
    ("zho", "zh"),
    ("rus", "ru"),
    ("pol", "pl"),
    ("tur", "tr"),
    ("swe", "sv"),
    ("nor", "no"),
    ("nob", "no"),
    ("dan", "da"),
    ("fin", "fi"),
    ("cze", "cs"),
    ("ces", "cs"),
    ("hun", "hu"),
    ("gre", "el"),
    ("ell", "el"),
    ("ara", "ar"),
    ("heb", "he"),
    ("hin", "hi"),
    ("ukr", "uk"),
    ("hrv", "hr"),
    ("srp", "sr"),
    ("rum", "ro"),
    ("ron", "ro"),
    ("tha", "th"),
    ("vie", "vi"),
];

/// A language tag split into its language and the rest, lower case, with
/// long codes made short: "ger" → ("de", ""), "de-CH" → ("de", "ch").
fn split_language(tag: &str) -> (String, String) {
    let tag = tag.trim().to_lowercase().replace('_', "-");
    let (main, rest) = tag.split_once('-').unwrap_or((&tag, ""));
    let main = LONG_CODES
        .iter()
        .find(|(long, _)| *long == main)
        .map_or(main, |(_, short)| short);
    (main.to_string(), rest.to_string())
}

/// Whether a track's language is the one a rule asks for. "de" takes every
/// German track, "de-CH" only Swiss German ones.
pub fn same_language(wanted: &str, track: &str) -> bool {
    let (want_main, want_rest) = split_language(wanted);
    let (main, rest) = split_language(track);
    want_main == main && (want_rest.is_empty() || want_rest == rest)
}

impl Rule {
    fn takes(&self, track: &Track) -> bool {
        let language = self.language.trim();
        let contains = self.contains.trim().to_lowercase();
        (language.is_empty() || language == "*" || same_language(language, &track.language))
            && (contains.is_empty() || track.name.to_lowercase().contains(&contains))
    }

    /// The more a rule says, the sooner it takes a track: a rule with a
    /// name before one without, a rule with a language before one without.
    fn rank(&self) -> (bool, bool) {
        let any = self.language.trim().is_empty() || self.language.trim() == "*";
        (self.contains.trim().is_empty(), any)
    }

    /// Reads a rule written as `LANG[~NAME][+default][+forced][+drop]`, e.g.
    /// `de+default`, `de~Forced+forced`, `*~Kommentar+drop`.
    pub fn parse(text: &str) -> Result<Rule, String> {
        let mut parts = text.split('+');
        let head = parts.next().unwrap_or("").trim();
        let (language, contains) = head.split_once('~').unwrap_or((head, ""));
        let mut rule = Rule {
            language: if language.trim() == "*" {
                String::new()
            } else {
                language.trim().to_string()
            },
            contains: contains.trim().to_string(),
            ..Rule::default()
        };
        if rule.language.is_empty() && rule.contains.is_empty() && language.trim() != "*" {
            return Err(format!("\"{text}\" names no language."));
        }
        for flag in parts {
            match flag.trim().to_lowercase().as_str() {
                "default" | "standard" => rule.default = true,
                "forced" | "erzwungen" => rule.forced = true,
                "drop" | "remove" | "entfernen" => rule.drop = true,
                other => return Err(format!("\"{other}\" is not default, forced or drop.")),
            }
        }
        Ok(rule)
    }

    /// Reads a list of rules separated by commas.
    pub fn parse_list(text: &str) -> Result<Vec<Rule>, String> {
        text.split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(Rule::parse)
            .collect()
    }
}

/// The rule as it is written on the command line.
impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let language = self.language.trim();
        f.write_str(if language.is_empty() { "*" } else { language })?;
        if !self.contains.trim().is_empty() {
            write!(f, "~{}", self.contains.trim())?;
        }
        for (on, flag) in [
            (self.default, "default"),
            (self.forced, "forced"),
            (self.drop, "drop"),
        ] {
            if on {
                write!(f, "+{flag}")?;
            }
        }
        Ok(())
    }
}

impl Preset {
    fn rules(&self, kind: Kind) -> (&[Rule], Others) {
        match kind {
            Kind::Audio => (&self.audio, self.other_audio),
            Kind::Subtitles => (&self.subtitles, self.other_subtitles),
            Kind::Video => (&[], Others::Keep),
        }
    }

    /// Arranges the tracks of one file: video first as it is, then audio,
    /// then subtitles, each in the order of the rules.
    ///
    /// A track goes to the rule that fits it best: a rule naming part of the
    /// name before one that does not, a rule naming a language before one for
    /// every language, else the first in the list. Tracks no rule takes stay
    /// behind them or are removed, as the preset says.
    ///
    /// When a rule asks for the default mark, the first track it takes
    /// becomes the kind's only default track; when no such rule finds a track,
    /// the marks of that kind stay as they are.
    ///
    /// Fails with `no_audio_left` when the file has sound and the preset would
    /// remove all of it.
    pub fn plan(&self, tracks: &[Track]) -> Result<Plan, String> {
        let mut layout: Vec<Wanted> = Vec::new();
        let mut missing: Vec<Missing> = Vec::new();
        for kind in [Kind::Video, Kind::Audio, Kind::Subtitles] {
            let of_kind: Vec<&Track> = tracks.iter().filter(|t| t.kind == kind).collect();
            let (rules, others) = self.rules(kind);
            // The rule each track goes to, if any.
            let picks: Vec<Option<usize>> = of_kind
                .iter()
                .map(|track| {
                    rules
                        .iter()
                        .enumerate()
                        .filter(|(_, rule)| rule.takes(track))
                        .min_by_key(|(i, rule)| (rule.rank(), *i))
                        .map(|(i, _)| i)
                })
                .collect();
            for (i, rule) in rules.iter().enumerate() {
                // A rule that removes and finds nothing has nothing to miss.
                if !rule.drop && !picks.contains(&Some(i)) {
                    missing.push(Missing {
                        kind,
                        rule: rule.to_string(),
                    });
                }
            }
            let mut order: Vec<usize> = (0..of_kind.len()).collect();
            // Stable: tracks of the same rule keep the order they had.
            order.sort_by_key(|&n| picks[n].unwrap_or(usize::MAX));
            let default_rule = order
                .iter()
                .filter_map(|&n| picks[n])
                .find(|&i| rules[i].default && !rules[i].drop);
            let mut default_given = false;
            let start = layout.len();
            for n in order {
                let track = of_kind[n];
                let mut wanted = Wanted::from_track(track);
                match picks[n].map(|i| &rules[i]) {
                    Some(rule) => {
                        wanted.keep = !rule.drop;
                        if rule.forced && kind == Kind::Subtitles {
                            wanted.forced = true;
                        }
                    }
                    None => wanted.keep = others == Others::Keep,
                }
                if let Some(chosen) = default_rule {
                    wanted.default = wanted.keep && !default_given && picks[n] == Some(chosen);
                    default_given |= wanted.default;
                }
                layout.push(wanted);
            }
            if kind == Kind::Audio && !of_kind.is_empty() && !layout[start..].iter().any(|w| w.keep)
            {
                return Err("no_audio_left".into());
            }
        }
        Ok(Plan { layout, missing })
    }

    /// A preset that does to other files what `layout` does to `model`: the
    /// kept tracks in their order, by language, with their marks. Where a
    /// language is there more than once, the track's name tells them apart.
    /// Removed tracks of other languages make the preset remove what no rule
    /// names.
    pub fn from_layout(name: &str, model: &[Track], layout: &[Wanted]) -> Preset {
        let mut preset = Preset {
            name: name.trim().to_string(),
            ..Preset::default()
        };
        for kind in [Kind::Audio, Kind::Subtitles] {
            let of_kind: Vec<(&Wanted, &Track)> = layout
                .iter()
                .filter_map(|w| model.iter().find(|t| t.id == w.id).map(|t| (w, t)))
                .filter(|(_, t)| t.kind == kind)
                .collect();
            let twice = |language: &str| {
                of_kind
                    .iter()
                    .filter(|(w, _)| same_language(&w.language, language))
                    .count()
                    > 1
            };
            let mut rules: Vec<Rule> = Vec::new();
            let mut drop_others = false;
            for (wanted, _) in &of_kind {
                let language = wanted.language.trim();
                let language = if language == "und" { "" } else { language };
                let named = !wanted.name.trim().is_empty();
                let contains = if (twice(language) || language.is_empty()) && named {
                    wanted.name.trim().to_string()
                } else {
                    String::new()
                };
                if !wanted.keep && contains.is_empty() {
                    // Removed and only told apart by its language: unless that
                    // language is kept, removing everything unnamed covers it.
                    let kept_too = of_kind
                        .iter()
                        .any(|(w, _)| w.keep && same_language(&w.language, language));
                    if !kept_too {
                        drop_others = true;
                        continue;
                    }
                }
                if language.is_empty() && contains.is_empty() {
                    // Nothing to know the track by: it falls to the others.
                    drop_others |= !wanted.keep;
                    continue;
                }
                let rule = Rule {
                    language: language.to_string(),
                    contains,
                    default: wanted.keep && wanted.default,
                    forced: wanted.keep && wanted.forced && kind == Kind::Subtitles,
                    drop: !wanted.keep,
                };
                let same_place =
                    |r: &Rule| r.language == rule.language && r.contains == rule.contains;
                if !rules.iter().any(same_place) {
                    rules.push(rule);
                }
            }
            let others = if drop_others {
                Others::Drop
            } else {
                Others::Keep
            };
            match kind {
                Kind::Audio => {
                    preset.audio = rules;
                    preset.other_audio = others;
                }
                _ => {
                    preset.subtitles = rules;
                    preset.other_subtitles = others;
                }
            }
        }
        preset
    }
}

/// The preset of this name, whatever its case.
pub fn find<'a>(presets: &'a [Preset], name: &str) -> Option<&'a Preset> {
    let name = name.trim().to_lowercase();
    presets
        .iter()
        .find(|p| p.name.trim().to_lowercase() == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: u32, kind: Kind, language: &str, name: &str, default: bool) -> Track {
        Track {
            id,
            number: id + 1,
            kind,
            codec: "C".into(),
            language: language.into(),
            name: name.into(),
            default,
            forced: false,
            channels: 0,
        }
    }

    /// English first and default, German second; subtitles English, German forced, German full.
    fn episode() -> Vec<Track> {
        vec![
            track(0, Kind::Video, "und", "", true),
            track(1, Kind::Audio, "en", "", true),
            track(2, Kind::Audio, "de", "", false),
            track(3, Kind::Subtitles, "en", "", false),
            track(4, Kind::Subtitles, "de", "Forced", false),
            track(5, Kind::Subtitles, "de", "", false),
        ]
    }

    fn german_first() -> Preset {
        Preset {
            name: "Deutsch zuerst".into(),
            audio: Rule::parse_list("de+default,en").unwrap(),
            subtitles: Rule::parse_list("de~forced+forced,de").unwrap(),
            other_audio: Others::Keep,
            other_subtitles: Others::Drop,
        }
    }

    fn order(plan: &Plan) -> Vec<u32> {
        plan.layout
            .iter()
            .filter(|w| w.keep)
            .map(|w| w.id)
            .collect()
    }

    fn wanted(plan: &Plan, id: u32) -> &Wanted {
        plan.layout.iter().find(|w| w.id == id).unwrap()
    }

    #[test]
    fn languages_are_matched_loosely() {
        assert!(same_language("de", "de-CH"));
        assert!(same_language("de", "ger"));
        assert!(same_language("ger", "de"));
        assert!(same_language("DE", "deu"));
        assert!(same_language("de-CH", "de-ch"));
        assert!(!same_language("de-CH", "de"));
        assert!(!same_language("de", "en"));
    }

    #[test]
    fn arranges_by_language() {
        let plan = german_first().plan(&episode()).unwrap();
        assert_eq!(order(&plan), [0, 2, 1, 4, 5]);
        assert!(plan.missing.is_empty());
        assert!(wanted(&plan, 2).default && !wanted(&plan, 1).default);
        assert!(wanted(&plan, 4).forced && !wanted(&plan, 5).forced);
        // English subtitles are named by no rule and removed.
        assert!(!wanted(&plan, 3).keep);
        // Every track is in the layout once.
        assert_eq!(plan.layout.len(), 6);
    }

    #[test]
    fn a_missing_language_is_reported_and_skipped() {
        let tracks: Vec<Track> = episode().into_iter().filter(|t| t.id != 2).collect();
        let plan = german_first().plan(&tracks).unwrap();
        assert_eq!(order(&plan), [0, 1, 4, 5]);
        assert_eq!(
            plan.missing,
            [Missing {
                kind: Kind::Audio,
                rule: "de+default".into()
            }]
        );
        // No German sound: the English track keeps its default mark.
        assert!(wanted(&plan, 1).default);
    }

    #[test]
    fn an_extra_track_follows_or_is_removed() {
        let mut tracks = episode();
        tracks.insert(3, track(6, Kind::Audio, "de", "Kommentar", false));
        let plan = german_first().plan(&tracks).unwrap();
        // The commentary is German too and goes with the German rule, after the main track.
        assert_eq!(order(&plan), [0, 2, 6, 1, 4, 5]);
        assert!(!wanted(&plan, 6).default);

        let mut preset = german_first();
        preset.audio.push(Rule::parse("*~kommentar+drop").unwrap());
        let plan = preset.plan(&tracks).unwrap();
        assert_eq!(order(&plan), [0, 2, 1, 4, 5]);
        assert!(!wanted(&plan, 6).keep);
        // Without commentary nothing is missing: the rule only removes.
        assert!(preset.plan(&episode()).unwrap().missing.is_empty());
    }

    #[test]
    fn all_sound_removed_is_refused() {
        let preset = Preset {
            audio: Rule::parse_list("fr").unwrap(),
            other_audio: Others::Drop,
            ..Preset::default()
        };
        assert_eq!(preset.plan(&episode()).unwrap_err(), "no_audio_left");
    }

    #[test]
    fn an_empty_preset_changes_nothing() {
        let tracks = episode();
        let plan = Preset::default().plan(&tracks).unwrap();
        let same: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        assert_eq!(plan.layout, same);
    }

    #[test]
    fn rules_read_and_write_alike() {
        for text in ["de+default", "de~Forced+forced", "*~Kommentar+drop", "en"] {
            assert_eq!(Rule::parse(text).unwrap().to_string(), text);
        }
        assert!(Rule::parse("de+loud").is_err());
        assert!(Rule::parse("").is_err());
        assert!(Rule::parse("de+Standard").unwrap().default);
    }

    #[test]
    fn a_layout_becomes_a_preset() {
        let tracks = episode();
        let mut layout: Vec<Wanted> = tracks.iter().map(Wanted::from_track).collect();
        layout.swap(1, 2);
        layout[1].default = true; // German
        layout[2].default = false;
        layout[3].keep = false; // English subtitles
        layout[4].forced = true;
        let preset = Preset::from_layout("Mine", &tracks, &layout);
        assert_eq!(preset.name, "Mine");
        let audio: Vec<String> = preset.audio.iter().map(Rule::to_string).collect();
        assert_eq!(audio, ["de+default", "en"]);
        let subs: Vec<String> = preset.subtitles.iter().map(Rule::to_string).collect();
        assert_eq!(subs, ["de~Forced+forced", "de"]);
        assert_eq!(preset.other_audio, Others::Keep);
        assert_eq!(preset.other_subtitles, Others::Drop);
        // Applied to the model, the preset gives the same arrangement.
        let plan = preset.plan(&tracks).unwrap();
        assert_eq!(order(&plan), [0, 2, 1, 4, 5]);
        assert!(wanted(&plan, 4).forced && wanted(&plan, 2).default);
    }

    #[test]
    fn presets_are_found_by_name() {
        let presets = vec![german_first()];
        assert!(find(&presets, "deutsch ZUERST").is_some());
        assert!(find(&presets, "other").is_none());
    }
}
