use std::{cmp::Ordering, time::Duration};

use serde::Deserialize;

const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/alxwuz/quillcord/releases/latest";
const VERSION_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct LatestRelease {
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
    // No release published yet.
    if response.status() == 404 {
        return Ok(None);
    }
    let body = response
        .error_for_status()
        .map_err(|error| format!("GitHub releases returned error: {error}"))?
        .text()
        .await
        .map_err(|error| format!("read GitHub release response: {error}"))?;

    newer_release(&body, env!("CARGO_PKG_VERSION"))
}

/// The latest release's version when it is newer than `current_version`.
/// GitHub's `releases/latest` already skips drafts and prereleases.
fn newer_release(body: &str, current_version: &str) -> std::result::Result<Option<String>, String> {
    let current = parse_version(current_version)
        .ok_or_else(|| format!("current version is not semver: {current_version}"))?;
    let release: LatestRelease =
        serde_json::from_str(body).map_err(|error| format!("parse GitHub release: {error}"))?;
    let version = release.tag_name.trim_start_matches('v').to_owned();
    Ok(parse_version(&version)
        .filter(|latest| latest > &current)
        .map(|_| version))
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
    use super::newer_release;

    #[test]
    fn newer_release_reports_only_newer_versions() {
        let body = r#"{"tag_name":"v0.2.0","name":"Quillcord 0.2.0"}"#;
        assert_eq!(
            newer_release(body, "0.1.0").unwrap().as_deref(),
            Some("0.2.0")
        );
        assert_eq!(newer_release(body, "0.2.0").unwrap(), None);
        assert_eq!(newer_release(body, "0.3.0").unwrap(), None);
        assert!(newer_release("not json", "0.1.0").is_err());
    }
}
