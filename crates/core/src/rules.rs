//! Rules for general renaming. They change the file name without its extension
//! and run one after another.

use crate::template::title_case;
use crate::Error;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    Start,
    #[default]
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseMode {
    Lower,
    Upper,
    Title,
    Sentence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Rule {
    /// Replace text; `regex` switches to regular expressions (`$1` refers to groups).
    Replace {
        find: String,
        #[serde(default)]
        with: String,
        #[serde(default)]
        regex: bool,
        #[serde(default)]
        case_sensitive: bool,
    },
    Case {
        mode: CaseMode,
    },
    Insert {
        text: String,
        #[serde(default)]
        position: Position,
    },
    /// Remove `count` characters starting at `from` (0 = first character).
    Remove {
        from: usize,
        count: usize,
    },
    /// Collapse repeated spaces and trim the ends.
    Trim,
    /// Add a running number.
    Number {
        #[serde(default = "one")]
        start: i64,
        #[serde(default = "one")]
        step: i64,
        #[serde(default = "two")]
        pad: usize,
        #[serde(default)]
        position: Position,
        #[serde(default = "space")]
        separator: String,
    },
}

fn one() -> i64 {
    1
}
fn two() -> usize {
    2
}
fn space() -> String {
    " ".into()
}

/// Checks rules before use, so a bad regular expression is reported once.
pub fn validate(rules: &[Rule]) -> Result<(), Error> {
    for rule in rules {
        if let Rule::Replace {
            find,
            regex: true,
            case_sensitive,
            ..
        } = rule
        {
            RegexBuilder::new(find)
                .case_insensitive(!case_sensitive)
                .build()
                .map_err(|e| Error::Rule(e.to_string()))?;
        }
    }
    Ok(())
}

/// Applies all rules to a file stem. `index` is the position of the file in the list.
pub fn apply(rules: &[Rule], stem: &str, index: usize) -> String {
    let mut name = stem.to_string();
    for rule in rules {
        name = match rule {
            Rule::Replace {
                find,
                with,
                regex,
                case_sensitive,
            } => {
                if find.is_empty() {
                    name
                } else {
                    let pattern = if *regex {
                        find.clone()
                    } else {
                        regex::escape(find)
                    };
                    match RegexBuilder::new(&pattern)
                        .case_insensitive(!case_sensitive)
                        .build()
                    {
                        Ok(re) if *regex => re.replace_all(&name, with.as_str()).into_owned(),
                        Ok(re) => re.replace_all(&name, regex::NoExpand(with)).into_owned(),
                        Err(_) => name,
                    }
                }
            }
            Rule::Case { mode } => match mode {
                CaseMode::Lower => name.to_lowercase(),
                CaseMode::Upper => name.to_uppercase(),
                CaseMode::Title => title_case(&name),
                CaseMode::Sentence => {
                    let lower = name.to_lowercase();
                    let mut chars = lower.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().chain(chars).collect(),
                        None => lower,
                    }
                }
            },
            Rule::Insert { text, position } => match position {
                Position::Start => format!("{text}{name}"),
                Position::End => format!("{name}{text}"),
            },
            Rule::Remove { from, count } => {
                let chars: Vec<char> = name.chars().collect();
                let start = (*from).min(chars.len());
                let end = start.saturating_add(*count).min(chars.len());
                chars[..start].iter().chain(chars[end..].iter()).collect()
            }
            Rule::Trim => name.split_whitespace().collect::<Vec<_>>().join(" "),
            Rule::Number {
                start,
                step,
                pad,
                position,
                separator,
            } => {
                let n = start + step * index as i64;
                let num = format!("{n:0pad$}", pad = *pad);
                match position {
                    Position::Start => format!("{num}{separator}{name}"),
                    Position::End => format!("{name}{separator}{num}"),
                }
            }
        };
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_plain_and_regex() {
        let rules = vec![
            Rule::Replace {
                find: "IMG_".into(),
                with: "Ferien ".into(),
                regex: false,
                case_sensitive: false,
            },
            Rule::Replace {
                find: r"(\d{4})(\d{2})(\d{2})".into(),
                with: "$1-$2-$3".into(),
                regex: true,
                case_sensitive: false,
            },
        ];
        assert_eq!(apply(&rules, "img_20240309", 0), "Ferien 2024-03-09");
    }

    #[test]
    fn plain_replace_does_not_expand_dollar() {
        let rules = vec![Rule::Replace {
            find: "a".into(),
            with: "$1".into(),
            regex: false,
            case_sensitive: true,
        }];
        assert_eq!(apply(&rules, "abc", 0), "$1bc");
    }

    #[test]
    fn numbering_case_remove_trim() {
        let rules = vec![
            Rule::Remove { from: 0, count: 4 },
            Rule::Trim,
            Rule::Case {
                mode: CaseMode::Title,
            },
            Rule::Number {
                start: 1,
                step: 1,
                pad: 3,
                position: Position::Start,
                separator: " - ".into(),
            },
        ];
        assert_eq!(apply(&rules, "xxx  hello   wORLD ", 4), "005 - Hello World");
    }

    #[test]
    fn rules_parse_from_json() {
        let json = r#"[{"type":"replace","find":"_","with":" "},{"type":"case","mode":"title"},{"type":"number"}]"#;
        let rules: Vec<Rule> = serde_json::from_str(json).unwrap();
        assert_eq!(apply(&rules, "my_file", 0), "My File 01");
    }

    #[test]
    fn invalid_regex_is_reported() {
        let rules = vec![Rule::Replace {
            find: "(".into(),
            with: String::new(),
            regex: true,
            case_sensitive: false,
        }];
        assert!(validate(&rules).is_err());
    }
}
