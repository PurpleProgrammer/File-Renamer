//! Episode lists as files: CSV for spreadsheets, JSON for programs, Markdown
//! and plain text for reading.

use crate::provider::Episode;
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListFormat {
    Csv,
    Json,
    Markdown,
    Text,
}

impl ListFormat {
    /// The format a file name asks for; anything unknown is plain text.
    pub fn of(path: &Path) -> Self {
        match crate::media::extension(path).as_str() {
            "csv" => ListFormat::Csv,
            "json" => ListFormat::Json,
            "md" | "markdown" => ListFormat::Markdown,
            _ => ListFormat::Text,
        }
    }
}

fn code(episode: &Episode) -> String {
    format!("S{:02}E{:02}", episode.season, episode.number)
}

fn csv_field(text: &str) -> String {
    // A leading =, +, - or @ would be run as a formula by spreadsheets.
    let risky = text.starts_with(['=', '+', '-', '@']);
    let text = if risky {
        format!("'{text}")
    } else {
        text.to_string()
    };
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

/// The list in the given format. Episodes keep the order they come in.
pub fn render(series: &str, episodes: &[Episode], format: ListFormat) -> String {
    let mut out = String::new();
    match format {
        ListFormat::Csv => {
            out.push_str("series,season,episode,title,airdate\r\n");
            for e in episodes {
                let _ = write!(
                    out,
                    "{},{},{},{},{}\r\n",
                    csv_field(series),
                    e.season,
                    e.number,
                    csv_field(&e.title),
                    e.airdate.as_deref().unwrap_or("")
                );
            }
        }
        ListFormat::Json => {
            let value = serde_json::json!({ "series": series, "episodes": episodes });
            out = serde_json::to_string_pretty(&value).unwrap_or_default();
            out.push('\n');
        }
        ListFormat::Markdown => {
            let cell = |text: &str| text.replace('|', r"\|").replace(['\n', '\r'], " ");
            let _ = writeln!(out, "# {series}");
            let mut season = None;
            for e in episodes {
                if season != Some(e.season) {
                    season = Some(e.season);
                    let head = if e.season == 0 {
                        "Specials".to_string()
                    } else {
                        format!("Season {}", e.season)
                    };
                    let _ = write!(
                        out,
                        "\n## {head}\n\n| Episode | Title | Aired |\n| --- | --- | --- |\n"
                    );
                }
                let _ = writeln!(
                    out,
                    "| {} | {} | {} |",
                    code(e),
                    cell(&e.title),
                    e.airdate.as_deref().unwrap_or("")
                );
            }
        }
        ListFormat::Text => {
            for e in episodes {
                let _ = write!(out, "{series} - {}", code(e));
                if !e.title.is_empty() {
                    let _ = write!(out, " - {}", e.title);
                }
                if let Some(date) = e.airdate.as_deref().filter(|d| !d.is_empty()) {
                    let _ = write!(out, " ({date})");
                }
                out.push('\n');
            }
        }
    }
    out
}

/// Writes the list to `path`, in the format its extension asks for.
pub fn export(path: &Path, series: &str, episodes: &[Episode]) -> Result<(), String> {
    let format = ListFormat::of(path);
    let mut text = render(series, episodes, format);
    if format == ListFormat::Csv {
        // The mark that tells spreadsheets the file is UTF-8.
        text.insert(0, '\u{feff}');
    }
    fs::write(path, text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<Episode> {
        let episode = |season, number, title: &str, date: Option<&str>| Episode {
            season,
            number,
            title: title.to_string(),
            airdate: date.map(String::from),
        };
        vec![
            episode(1, 1, "Secrets", Some("2017-12-01")),
            episode(1, 2, "Lies, \"all\" of them", None),
            episode(2, 1, "=SUM(A1)|x", Some("2019-06-21")),
        ]
    }

    #[test]
    fn csv_quotes_what_needs_it_and_defuses_formulas() {
        let text = render("Dark", &list(), ListFormat::Csv);
        let lines: Vec<&str> = text.split("\r\n").collect();
        assert_eq!(lines[0], "series,season,episode,title,airdate");
        assert_eq!(lines[1], "Dark,1,1,Secrets,2017-12-01");
        assert_eq!(lines[2], "Dark,1,2,\"Lies, \"\"all\"\" of them\",");
        assert_eq!(lines[3], "Dark,2,1,'=SUM(A1)|x,2019-06-21");
    }

    #[test]
    fn text_and_markdown_read_well() {
        let text = render("Dark", &list(), ListFormat::Text);
        assert!(text.starts_with("Dark - S01E01 - Secrets (2017-12-01)\n"));
        assert!(text.contains("Dark - S01E02 - Lies, \"all\" of them\n"));
        let md = render("Dark", &list(), ListFormat::Markdown);
        assert!(md.starts_with("# Dark\n\n## Season 1\n"));
        assert!(md.contains("\n## Season 2\n"));
        assert!(md.contains(r"| S02E01 | =SUM(A1)\|x | 2019-06-21 |"));
    }

    #[test]
    fn the_file_name_chooses_the_format() {
        let dir = tempfile::tempdir().unwrap();
        let json = dir.path().join("dark.JSON");
        export(&json, "Dark", &list()).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&json).unwrap()).unwrap();
        assert_eq!(value["series"], "Dark");
        assert_eq!(value["episodes"][2]["season"], 2);
        let csv = dir.path().join("dark.csv");
        export(&csv, "Dark", &list()).unwrap();
        assert!(fs::read(&csv).unwrap().starts_with(&[0xEF, 0xBB, 0xBF]));
        assert_eq!(ListFormat::of(Path::new("x.txt")), ListFormat::Text);
    }
}
