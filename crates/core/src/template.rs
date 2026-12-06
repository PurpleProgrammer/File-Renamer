//! Name templates.
//!
//! Syntax:
//! - `{key}` inserts a value, `{key:02}` pads a number with zeros,
//!   `{date:%Y-%m-%d}` formats a date.
//! - `{key|upper|replace(a,b)}` applies filters from left to right.
//! - `[ ... ]` is an optional group: it is dropped when a value inside is empty.
//! - `/` in literal text starts a new folder.
//! - `{{`, `}}`, `\[` and `\]` produce the literal characters.

use crate::Error;
use chrono::format::{Item, StrftimeItems};
use chrono::NaiveDateTime;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Num(i64),
    Date(NaiveDateTime),
}

impl Value {
    pub fn text(s: impl Into<String>) -> Self {
        Value::Text(s.into())
    }
}

pub type Values = BTreeMap<String, Value>;

#[derive(Debug, Clone, PartialEq)]
struct Filter {
    name: String,
    args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Lit(String),
    Field {
        key: String,
        spec: Option<String>,
        filters: Vec<Filter>,
    },
    Optional(Vec<Node>),
}

#[derive(Debug, Clone)]
pub struct Template {
    nodes: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    /// Relative path without extension, `/` separates folders.
    pub text: String,
    /// Keys that were requested outside optional groups but had no value.
    pub missing: Vec<String>,
}

const FILTERS: &[&str] = &[
    "upper",
    "lower",
    "title",
    "trim",
    "ascii",
    "dots",
    "underscores",
    "replace",
    "first",
    "pad",
];

impl Template {
    pub fn parse(src: &str) -> Result<Self, Error> {
        let chars: Vec<char> = src.chars().collect();
        let mut pos = 0;
        let nodes = parse_nodes(&chars, &mut pos, false)?;
        if pos < chars.len() {
            return Err(Error::Template("unexpected ']'".into()));
        }
        Ok(Template { nodes })
    }

    /// Whether the template asks for one of these keys.
    pub fn uses(&self, keys: &[&str]) -> bool {
        fn any(nodes: &[Node], keys: &[&str]) -> bool {
            nodes.iter().any(|node| match node {
                Node::Lit(_) => false,
                Node::Field { key, .. } => keys.contains(&key.as_str()),
                Node::Optional(inner) => any(inner, keys),
            })
        }
        any(&self.nodes, keys)
    }

    pub fn render(&self, values: &Values) -> Rendered {
        let mut missing = Vec::new();
        let raw = render_nodes(&self.nodes, values, &mut missing, false).unwrap_or_default();
        missing.sort();
        missing.dedup();
        Rendered {
            text: clean_path(&raw),
            missing,
        }
    }
}

fn parse_nodes(chars: &[char], pos: &mut usize, in_group: bool) -> Result<Vec<Node>, Error> {
    let mut nodes = Vec::new();
    let mut lit = String::new();
    while *pos < chars.len() {
        let c = chars[*pos];
        match c {
            '\\' if matches!(chars.get(*pos + 1), Some('[') | Some(']')) => {
                lit.push(chars[*pos + 1]);
                *pos += 2;
            }
            '{' if chars.get(*pos + 1) == Some(&'{') => {
                lit.push('{');
                *pos += 2;
            }
            '}' if chars.get(*pos + 1) == Some(&'}') => {
                lit.push('}');
                *pos += 2;
            }
            '{' => {
                let end = chars[*pos..]
                    .iter()
                    .position(|&x| x == '}')
                    .ok_or_else(|| Error::Template("missing '}'".into()))?;
                let inner: String = chars[*pos + 1..*pos + end].iter().collect();
                if !lit.is_empty() {
                    nodes.push(Node::Lit(std::mem::take(&mut lit)));
                }
                nodes.push(parse_field(&inner)?);
                *pos += end + 1;
            }
            '}' => return Err(Error::Template("unexpected '}'".into())),
            '[' => {
                *pos += 1;
                if !lit.is_empty() {
                    nodes.push(Node::Lit(std::mem::take(&mut lit)));
                }
                let inner = parse_nodes(chars, pos, true)?;
                if chars.get(*pos) != Some(&']') {
                    return Err(Error::Template("missing ']'".into()));
                }
                *pos += 1;
                nodes.push(Node::Optional(inner));
            }
            ']' => {
                if in_group {
                    break;
                }
                return Err(Error::Template("unexpected ']'".into()));
            }
            _ => {
                lit.push(c);
                *pos += 1;
            }
        }
    }
    if !lit.is_empty() {
        nodes.push(Node::Lit(lit));
    }
    Ok(nodes)
}

fn parse_field(inner: &str) -> Result<Node, Error> {
    let mut parts = inner.split('|');
    let head = parts.next().unwrap_or("").trim();
    let (key, spec) = match head.split_once(':') {
        Some((k, s)) => (k.trim(), Some(s.to_string())),
        None => (head, None),
    };
    if key.is_empty() || !key.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(Error::Template(format!(
            "invalid placeholder '{{{inner}}}'"
        )));
    }
    let mut filters = Vec::new();
    for part in parts {
        let part = part.trim();
        let (name, args) = match part.split_once('(') {
            Some((n, rest)) => {
                let rest = rest
                    .strip_suffix(')')
                    .ok_or_else(|| Error::Template(format!("missing ')' in '{part}'")))?;
                let args = rest
                    .split(',')
                    .map(|a| a.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
                    .collect();
                (n.trim(), args)
            }
            None => (part, Vec::new()),
        };
        if !FILTERS.contains(&name) {
            return Err(Error::Template(format!("unknown filter '{name}'")));
        }
        filters.push(Filter {
            name: name.to_string(),
            args,
        });
    }
    Ok(Node::Field {
        key: key.to_string(),
        spec,
        filters,
    })
}

/// Returns `None` when the nodes belong to an optional group with an empty value.
fn render_nodes(
    nodes: &[Node],
    values: &Values,
    missing: &mut Vec<String>,
    optional: bool,
) -> Option<String> {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Lit(s) => out.push_str(s),
            Node::Field { key, spec, filters } => {
                let mut text = values
                    .get(key)
                    .map(|v| format_value(v, spec.as_deref()))
                    .unwrap_or_default();
                for f in filters {
                    text = apply_filter(&text, f);
                }
                let text = sanitize_value(&text);
                if text.is_empty() {
                    if optional {
                        return None;
                    }
                    missing.push(key.clone());
                }
                out.push_str(&text);
            }
            Node::Optional(inner) => {
                if let Some(s) = render_nodes(inner, values, missing, true) {
                    out.push_str(&s);
                } else if optional {
                    // Nested group vanished; the outer group stays.
                }
            }
        }
    }
    Some(out)
}

fn format_value(value: &Value, spec: Option<&str>) -> String {
    match value {
        Value::Num(n) => match spec.and_then(|s| s.trim().parse::<usize>().ok()) {
            Some(width) => format!("{n:0width$}"),
            None => n.to_string(),
        },
        Value::Text(s) => match (
            spec.and_then(|x| x.trim().parse::<usize>().ok()),
            s.parse::<i64>(),
        ) {
            (Some(width), Ok(n)) => format!("{n:0width$}"),
            _ => s.clone(),
        },
        Value::Date(d) => {
            let fmt = spec.filter(|s| !s.trim().is_empty()).unwrap_or("%Y-%m-%d");
            let items: Vec<Item> = StrftimeItems::new(fmt).collect();
            if items.iter().any(|i| matches!(i, Item::Error)) {
                d.format("%Y-%m-%d").to_string()
            } else {
                d.format_with_items(items.into_iter()).to_string()
            }
        }
    }
}

fn apply_filter(text: &str, f: &Filter) -> String {
    let arg = |i: usize| f.args.get(i).map(String::as_str).unwrap_or("");
    match f.name.as_str() {
        "upper" => text.to_uppercase(),
        "lower" => text.to_lowercase(),
        "title" => title_case(text),
        "trim" => text.trim().to_string(),
        "ascii" => to_ascii(text),
        "dots" => text.split_whitespace().collect::<Vec<_>>().join("."),
        "underscores" => text.split_whitespace().collect::<Vec<_>>().join("_"),
        "replace" => {
            if arg(0).is_empty() {
                text.to_string()
            } else {
                text.replace(arg(0), arg(1))
            }
        }
        "first" => {
            let n = arg(0).parse::<usize>().unwrap_or(1);
            text.chars().take(n).collect()
        }
        "pad" => {
            let width = arg(0).parse::<usize>().unwrap_or(2);
            match text.parse::<i64>() {
                Ok(n) => format!("{n:0width$}"),
                Err(_) => text.to_string(),
            }
        }
        _ => text.to_string(),
    }
}

pub fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if c.is_alphanumeric() || c == '\'' || c == '’' {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

pub fn to_ascii(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let rep = match c {
            'ä' => "ae",
            'ö' => "oe",
            'ü' => "ue",
            'Ä' => "Ae",
            'Ö' => "Oe",
            'Ü' => "Ue",
            'ß' => "ss",
            'à' | 'á' | 'â' | 'ã' | 'å' => "a",
            'À' | 'Á' | 'Â' | 'Ã' | 'Å' => "A",
            'è' | 'é' | 'ê' | 'ë' => "e",
            'È' | 'É' | 'Ê' | 'Ë' => "E",
            'ì' | 'í' | 'î' | 'ï' => "i",
            'Ì' | 'Í' | 'Î' | 'Ï' => "I",
            'ò' | 'ó' | 'ô' | 'õ' | 'ø' => "o",
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ø' => "O",
            'ù' | 'ú' | 'û' => "u",
            'Ù' | 'Ú' | 'Û' => "U",
            'ç' => "c",
            'Ç' => "C",
            'ñ' => "n",
            'Ñ' => "N",
            'æ' => "ae",
            'Æ' => "Ae",
            'œ' => "oe",
            '’' | '‘' => "'",
            '“' | '”' => "'",
            '–' | '—' => "-",
            _ => {
                if c.is_ascii() {
                    out.push(c);
                }
                continue;
            }
        };
        out.push_str(rep);
    }
    out
}

/// Makes a single value safe to use inside a file name on Windows, macOS and Linux.
pub fn sanitize_value(text: &str) -> String {
    let text = text.replace(": ", " - ");
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '/' | '\\' | '|' | ':' => out.push('-'),
            '"' => out.push('\''),
            '?' | '*' | '<' | '>' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

/// Cleans each folder and file component: collapses spaces, trims, removes trailing dots.
pub fn clean_path(raw: &str) -> String {
    raw.split('/')
        .map(|part| {
            let collapsed = part.split_whitespace().collect::<Vec<_>>().join(" ");
            collapsed.trim_end_matches(['.', ' ']).trim().to_string()
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(pairs: &[(&str, Value)]) -> Values {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn a_colon_becomes_a_dash_unless_the_template_removes_it() {
        let mut values = Values::new();
        values.insert("n".into(), Value::text("Mission: Impossible"));
        let render = |src: &str| Template::parse(src).unwrap().render(&values).text;
        assert_eq!(render("{n}"), "Mission - Impossible");
        assert_eq!(render("{n|replace(:,)}"), "Mission Impossible");
    }

    #[test]
    fn renders_fields_padding_and_filters() {
        let v = vals(&[
            ("n", Value::text("Dark")),
            ("s", Value::Num(1)),
            ("e", Value::Num(3)),
            ("t", Value::text("Past: and Present?")),
        ]);
        let t = Template::parse("{n|upper} - S{s:02}E{e:02} - {t}").unwrap();
        assert_eq!(t.render(&v).text, "DARK - S01E03 - Past - and Present");
    }

    #[test]
    fn optional_group_disappears_without_value() {
        let t = Template::parse("{n}[ ({y})]").unwrap();
        let with = vals(&[("n", Value::text("Heat")), ("y", Value::Num(1995))]);
        let without = vals(&[("n", Value::text("Heat"))]);
        assert_eq!(t.render(&with).text, "Heat (1995)");
        let r = t.render(&without);
        assert_eq!(r.text, "Heat");
        assert!(r.missing.is_empty());
    }

    #[test]
    fn reports_missing_and_builds_folders() {
        let t = Template::parse("{artist}/{album}/{track:02} {title}").unwrap();
        let v = vals(&[
            ("artist", Value::text("AC/DC")),
            ("track", Value::Num(7)),
            ("title", Value::text("Thunderstruck")),
        ]);
        let r = t.render(&v);
        assert_eq!(r.text, "AC-DC/07 Thunderstruck");
        assert_eq!(r.missing, vec!["album".to_string()]);
    }

    #[test]
    fn formats_dates_and_survives_bad_format() {
        let d = chrono::NaiveDate::from_ymd_opt(2024, 3, 9)
            .unwrap()
            .and_hms_opt(8, 5, 1)
            .unwrap();
        let v = vals(&[("date", Value::Date(d))]);
        let t = Template::parse("{date:%Y}/{date:%Y-%m-%d %H.%M.%S}").unwrap();
        assert_eq!(t.render(&v).text, "2024/2024-03-09 08.05.01");
        let bad = Template::parse("{date:%Q}").unwrap();
        assert_eq!(bad.render(&v).text, "2024-03-09");
    }

    #[test]
    fn rejects_broken_templates() {
        assert!(Template::parse("{n").is_err());
        assert!(Template::parse("{n|nope}").is_err());
        assert!(Template::parse("a]").is_err());
        assert!(Template::parse("[a").is_err());
    }

    #[test]
    fn ascii_filter_transliterates_german() {
        let v = vals(&[("n", Value::text("Die Brücke über Zürich"))]);
        let t = Template::parse("{n|ascii|dots}").unwrap();
        assert_eq!(t.render(&v).text, "Die.Bruecke.ueber.Zuerich");
    }
}
