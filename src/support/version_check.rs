//! One request at startup to see whether a newer Quillcord release exists on
//! GitHub. There is no auto-updater; the window just shows a notice.

use std::{cmp::Ordering, time::Duration};

use serde::Deserialize;

const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/alxwuz/quillcord/releases/latest";
const VERSION_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// The parts of GitHub's "latest release" response we use. That endpoint
/// already skips drafts and pre-releases.
#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ComparableVersion {
    parts: [u64; 3],
    prerelease: bool,
}

impl Ord for ComparableVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.parts
            .cmp(&other.parts)
            .then_with(|| other.prerelease.cmp(&self.prerelease))
    }
}

impl PartialOrd for ComparableVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `Ok(Some(version))` when GitHub has a release newer than this build.
pub async fn check_latest_version() -> std::result::Result<Option<String>, String> {
    let client = super::tls::http_client_builder()?
        .timeout(VERSION_CHECK_TIMEOUT)
        .user_agent(format!("quillcord/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| format!("build version-check HTTP client: {error}"))?;
    let response = client
        .get(LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| format!("request latest GitHub release: {error}"))?;
    if response.status().as_u16() == 404 {
        // No release published yet.
        return Ok(None);
    }
    let body = response
        .error_for_status()
        .map_err(|error| format!("GitHub releases returned error: {error}"))?
        .text()
        .await
        .map_err(|error| format!("read GitHub release response: {error}"))?;

    newer_release_from_response(&body, env!("CARGO_PKG_VERSION"))
}

fn newer_release_from_response(
    body: &str,
    current_version: &str,
) -> std::result::Result<Option<String>, String> {
    let current = parse_version(current_version)
        .ok_or_else(|| format!("current version is not semver: {current_version}"))?;
    let release: GithubRelease = serde_json::from_str(body)
        .map_err(|error| format!("parse GitHub release response: {error}"))?;
    let Some(latest) = parse_version(&release.tag_name) else {
        return Ok(None);
    };
    let version = release.tag_name.trim_start_matches('v').to_owned();
    Ok((latest > current).then_some(version))
}

fn parse_version(value: &str) -> Option<ComparableVersion> {
    let value = value.strip_prefix('v').unwrap_or(value);
    let core = value.split_once('+').map_or(value, |(core, _)| core);
    let (core, prerelease) = match core.split_once('-') {
        Some((core, _)) => (core, true),
        None => (core, false),
    };
    let mut parts = [0; 3];
    let mut iter = core.split('.');
    for part in &mut parts {
        *part = iter.next()?.parse().ok()?;
    }
    if iter.next().is_some() {
        return None;
    }
    Some(ComparableVersion { parts, prerelease })
}

#[cfg(test)]
mod tests {
    use super::newer_release_from_response;

    #[test]
    fn newer_release_is_reported_without_v_prefix() {
        let body = r#"{"tag_name":"v0.2.0","name":"Quillcord 0.2.0"}"#;
        let latest = newer_release_from_response(body, "0.1.0").expect("response parses");
        assert_eq!(latest.as_deref(), Some("0.2.0"));
    }

    #[test]
    fn same_or_older_release_is_ignored() {
        for tag in ["v0.1.0", "0.0.9", "v0.1.0-rc.1"] {
            let body = format!(r#"{{"tag_name":"{tag}"}}"#);
            let latest = newer_release_from_response(&body, "0.1.0").expect("response parses");
            assert_eq!(latest, None, "{tag}");
        }
    }

    #[test]
    fn unparseable_tag_is_ignored() {
        let body = r#"{"tag_name":"nightly"}"#;
        let latest = newer_release_from_response(body, "0.1.0").expect("response parses");
        assert_eq!(latest, None);
    }
}
