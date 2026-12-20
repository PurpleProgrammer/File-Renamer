//! Finding the newest version on the release page, test versions included.
//!
//! The usual update search asks for `releases/latest`, which GitHub answers
//! with the newest full release only. Whoever wants to try test versions
//! (marked as pre-release on GitHub) gets the newest of all releases instead,
//! full or test, whichever has the higher version number.

use semver::Version;
use serde_json::Value as Json;

/// The list of releases, newest first. Drafts are only seen by the owner.
pub const LIST: &str =
    "https://api.github.com/repos/PurpleProgrammer/File-Renamer/releases?per_page=30";

/// The file in each release that tells the updater what to download.
pub const UPDATER_FILE: &str = "latest.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// Marked as pre-release on GitHub: a test version.
    pub beta: bool,
    /// The address of the release's `latest.json`.
    pub updater_url: String,
    /// The release page, for "What is new?".
    pub page: String,
}

/// The release with the highest version among those that the app can update
/// itself from. With `beta` false, test versions are left out.
pub fn newest(list: &Json, beta: bool) -> Option<Release> {
    list.as_array()?
        .iter()
        .filter_map(release)
        .filter(|release| beta || !release.beta)
        .max_by(|a, b| a.version.cmp(&b.version))
}

fn release(item: &Json) -> Option<Release> {
    if item["draft"].as_bool().unwrap_or(false) {
        return None;
    }
    let tag = item["tag_name"].as_str()?;
    let version = Version::parse(tag.trim_start_matches('v')).ok()?;
    let updater_url = item["assets"]
        .as_array()?
        .iter()
        .find(|asset| asset["name"].as_str() == Some(UPDATER_FILE))?["browser_download_url"]
        .as_str()?
        .to_string();
    Some(Release {
        beta: item["prerelease"].as_bool().unwrap_or(false) || !version.pre.is_empty(),
        version,
        updater_url,
        page: item["html_url"].as_str().unwrap_or_default().to_string(),
    })
}

/// Whether a version number names a test version, such as `0.8.0-beta.1`.
pub fn is_beta(version: &str) -> bool {
    Version::parse(version.trim_start_matches('v')).is_ok_and(|v| !v.pre.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(tag: &str, prerelease: bool, draft: bool, with_json: bool) -> Json {
        let assets = if with_json {
            json!([
                { "name": "File.Renamer_x64-setup.exe", "browser_download_url": "https://example.org/setup.exe" },
                { "name": "latest.json", "browser_download_url": format!("https://example.org/{tag}/latest.json") }
            ])
        } else {
            json!([])
        };
        json!({
            "tag_name": tag,
            "prerelease": prerelease,
            "draft": draft,
            "html_url": format!("https://example.org/{tag}"),
            "assets": assets
        })
    }

    #[test]
    fn beta_newer_than_release_is_offered_only_with_beta() {
        let list = json!([
            item("v0.8.0-beta.1", true, false, true),
            item("v0.7.0", false, false, true)
        ]);
        let stable = newest(&list, false).unwrap();
        assert_eq!(stable.version.to_string(), "0.7.0");
        assert!(!stable.beta);
        let beta = newest(&list, true).unwrap();
        assert_eq!(beta.version.to_string(), "0.8.0-beta.1");
        assert!(beta.beta);
        assert_eq!(
            beta.updater_url,
            "https://example.org/v0.8.0-beta.1/latest.json"
        );
        assert_eq!(beta.page, "https://example.org/v0.8.0-beta.1");
    }

    #[test]
    fn full_release_wins_over_its_own_betas() {
        let list = json!([
            item("v0.8.0", false, false, true),
            item("v0.8.0-beta.2", true, false, true),
            item("v0.8.0-beta.1", true, false, true)
        ]);
        assert_eq!(newest(&list, true).unwrap().version.to_string(), "0.8.0");
    }

    #[test]
    fn beta_numbers_count_as_numbers() {
        let list = json!([
            item("v0.8.0-beta.2", true, false, true),
            item("v0.8.0-beta.10", true, false, true)
        ]);
        assert_eq!(
            newest(&list, true).unwrap().version.to_string(),
            "0.8.0-beta.10"
        );
    }

    #[test]
    fn drafts_and_releases_without_updater_file_are_skipped() {
        let list = json!([
            item("v0.9.0", false, true, true),
            item("v0.8.1", false, false, false),
            item("nightly", true, false, true),
            item("v0.8.0", false, false, true)
        ]);
        assert_eq!(newest(&list, true).unwrap().version.to_string(), "0.8.0");
        assert_eq!(newest(&json!([]), true), None);
        assert_eq!(newest(&json!({ "message": "rate limited" }), true), None);
    }

    #[test]
    fn tells_test_versions() {
        assert!(is_beta("0.8.0-beta.1"));
        assert!(is_beta("v0.8.0-rc.1"));
        assert!(!is_beta("0.7.0"));
        assert!(!is_beta("nonsense"));
    }
}
