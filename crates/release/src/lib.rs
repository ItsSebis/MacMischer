//! Finding a newer Release on GitHub and fetching its asset with the digest checked.
//! The contract a Release must meet is in `docs/RELEASING.md`; each caller names its own asset.

use sha2::{Digest, Sha256};
use std::time::Duration;

const LATEST_URL: &str = "https://api.github.com/repos/ItsSebis/MacMischer/releases/latest";

/// A Release newer than the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    /// The Release page.
    pub url: String,
    /// The caller's asset, when the Release meets the contract for it; None means announce-only.
    pub asset: Option<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub url: String,
    /// Lowercase hex SHA-256 published by GitHub.
    pub sha256: String,
}

/// The Release in a GitHub `releases/latest` body if it is strictly newer than `current`.
/// `asset_name` gives the caller's asset name for a version.
pub fn newer(current: &str, json: &str, asset_name: impl Fn(&str) -> String) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let tag = v["tag_name"].as_str()?;
    let version = tag.trim_start_matches('v').to_string();
    if parse_version(&version)? <= parse_version(current)? {
        return None;
    }
    let notes = v["body"].as_str().unwrap_or_default().to_string();
    let url = v["html_url"].as_str()?.to_string();
    // Contract rule 1: the tag is exactly `v<ver>`; anything else is announce-only.
    let asset = (tag == format!("v{version}")).then(|| contract_asset(&v, &asset_name(&version))).flatten();
    Some(Release { version, notes, url, asset })
}

/// The single asset named `want` if it carries a well-formed sha256 digest (contract rules 2, 3).
fn contract_asset(release: &serde_json::Value, want: &str) -> Option<Asset> {
    let mut matching = release["assets"].as_array()?.iter().filter(|a| a["name"].as_str() == Some(want));
    let asset = matching.next()?;
    if matching.next().is_some() {
        return None;
    }
    let hex = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(Asset { url: asset["browser_download_url"].as_str()?.to_string(), sha256: hex.to_ascii_lowercase() })
}

/// `major.minor.patch`, numbers only; anything else (e.g. a prerelease suffix) is unparseable.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut parts = s.split('.').map(|p| p.parse::<u64>().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// Lowercase hex SHA-256 of `bytes`, to compare with [`Asset::sha256`].
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The raw `releases/latest` JSON from GitHub, or None on any failure (offline, rate limit).
pub fn fetch_latest() -> Option<String> {
    agent(Duration::from_secs(10))
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "MacMischer")
        .call()
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()
}

/// Download an asset (up to 200 MB). The error is meant for the Operator.
pub fn download(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent(Duration::from_secs(300))
        .get(url)
        .header("User-Agent", "MacMischer")
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;
    resp.body_mut()
        .with_config()
        .limit(200 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("Download failed: {e}"))
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(timeout)).build().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";

    fn body(tag: &str, assets: &str) -> String {
        format!(r#"{{"tag_name":"{tag}","body":"n","html_url":"https://x.test/{tag}","assets":[{assets}]}}"#)
    }

    fn asset(name: &str) -> String {
        format!(r#"{{"name":"{name}","digest":"sha256:{}","browser_download_url":"https://x.test/{name}"}}"#, SHA.to_uppercase())
    }

    fn name(v: &str) -> String {
        format!("MacMischer-{v}-test")
    }

    #[test]
    fn newer_release_with_its_asset() {
        let r = newer("0.1.0", &body("v0.2.0", &asset("MacMischer-0.2.0-test")), name).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.asset, Some(Asset { url: "https://x.test/MacMischer-0.2.0-test".into(), sha256: SHA.into() }));
    }

    #[test]
    fn not_newer_is_none() {
        assert_eq!(newer("0.2.0", &body("v0.2.0", ""), name), None);
        assert_eq!(newer("0.2.0", &body("v0.1.9", ""), name), None);
    }

    #[test]
    fn missing_or_duplicate_asset_is_announce_only() {
        assert_eq!(newer("0.1.0", &body("v0.2.0", &asset("other")), name).unwrap().asset, None);
        let two = format!("{},{}", asset("MacMischer-0.2.0-test"), asset("MacMischer-0.2.0-test"));
        assert_eq!(newer("0.1.0", &body("v0.2.0", &two), name).unwrap().asset, None);
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3-rc1"), None);
    }
}
