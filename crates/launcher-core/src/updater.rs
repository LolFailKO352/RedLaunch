use crate::minecraft::download::ProgressEvent;
use crate::{LauncherError, LauncherPaths, Result};
use futures::StreamExt;
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::UnboundedSender;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_OWNER: &str = "LolFailKO352";
pub const REPO_NAME: &str = "RedLaunch";
pub const RELEASES_PAGE_URL: &str = "https://github.com/LolFailKO352/RedLaunch/releases";

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size: u64,
    pub sha256sums_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    assets: Vec<GhAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

/// Checks GitHub Releases for the latest version of RedLaunch and matches the best native installer
/// for the current OS & CPU architecture.
pub async fn check_for_updates(client: &Client) -> Result<UpdateInfo> {
    let url = format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest");
    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;

    if !resp.status().is_success() {
        let status = resp.status();
        return Err(LauncherError::Other(format!(
            "GitHub release check returned HTTP {status}"
        )));
    }

    let rel: GhRelease = resp.json().await?;
    let latest_clean = rel.tag_name.trim().trim_start_matches('v').to_string();
    let update_available = is_newer_version(CURRENT_VERSION, &latest_clean);
    let best = select_best_asset(&rel.assets);
    let sha_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.browser_download_url.clone());

    let notes = rel
        .body
        .unwrap_or_default()
        .lines()
        .take(12)
        .collect::<Vec<_>>()
        .join("\n");

    Ok(UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: latest_clean,
        update_available,
        release_url: rel.html_url,
        release_notes: notes,
        asset_name: best.as_ref().map(|a| a.name.clone()),
        asset_url: best.as_ref().map(|a| a.browser_download_url.clone()),
        asset_size: best.as_ref().map(|a| a.size).unwrap_or(0),
        sha256sums_url: sha_url,
    })
}

/// Downloads the matched installer/archive into `<data>/updates/` with live progress and verifies
/// its SHA-256 digest against `SHA256SUMS.txt` when available.
pub async fn download_update(
    client: &Client,
    paths: &LauncherPaths,
    info: &UpdateInfo,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<PathBuf> {
    let asset_url = info
        .asset_url
        .as_deref()
        .ok_or_else(|| LauncherError::Other("No matching installer asset found for this platform.".into()))?;
    let asset_name = info
        .asset_name
        .as_deref()
        .ok_or_else(|| LauncherError::Other("Missing update asset filename.".into()))?;

    tokio::fs::create_dir_all(&paths.updates).await?;
    let dest = paths.updates.join(asset_name);

    // Fetch expected SHA-256 from SHA256SUMS.txt if present
    let expected_sha256 = if let Some(sums_url) = &info.sha256sums_url {
        if let Ok(resp) = client.get(sums_url).send().await {
            if let Ok(text) = resp.text().await {
                parse_sha256_for_asset(&text, asset_name)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let resp = client.get(asset_url).send().await?.error_for_status()?;
    let total = resp.content_length().unwrap_or(info.asset_size).max(1) as usize;

    let mut file = File::create(&dest).await?;
    let mut hasher = Sha256::new();
    let mut downloaded: usize = 0;
    let mut stream = resp.bytes_stream();

    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        file.write_all(&bytes).await?;
        hasher.update(&bytes);
        downloaded += bytes.len();
        if let Some(tx) = progress_tx {
            let _ = tx.send(ProgressEvent {
                stage: "Updating".to_string(),
                current: downloaded.min(total),
                total,
                message: format!(
                    "Downloading {} ({:.1} / {:.1} MB)...",
                    asset_name,
                    downloaded as f64 / 1_048_576.0,
                    total as f64 / 1_048_576.0
                ),
            });
        }
    }
    file.flush().await?;
    drop(file);

    if let Some(expected) = expected_sha256 {
        let actual = hex::encode(hasher.finalize());
        if !actual.eq_ignore_ascii_case(&expected) {
            let _ = tokio::fs::remove_file(&dest).await;
            return Err(LauncherError::Other(format!(
                "SHA-256 checksum mismatch for {asset_name}! Download aborted for safety."
            )));
        }
    }

    Ok(dest)
}

fn parse_sha256_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == asset_name && hash.len() == 64 {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn select_best_asset(assets: &[GhAsset]) -> Option<GhAsset> {
    let find_suffix = |suffix: &str| {
        assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(suffix))
            .cloned()
    };

    #[cfg(target_os = "windows")]
    {
        return find_suffix("-windows-x86_64-setup.exe")
            .or_else(|| find_suffix("-windows-x86_64-portable.zip"));
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        return find_suffix("-macos-arm64.dmg")
            .or_else(|| find_suffix("-macos-arm64.tar.gz"));
    }

    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        return find_suffix("-macos-x86_64.dmg")
            .or_else(|| find_suffix("-macos-x86_64.tar.gz"));
    }

    #[cfg(target_os = "linux")]
    {
        let os_release = std::fs::read_to_string("/etc/os-release")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_rpm = os_release.contains("fedora")
            || os_release.contains("nobara")
            || os_release.contains("rhel")
            || os_release.contains("centos")
            || os_release.contains("opensuse")
            || os_release.contains("suse")
            || os_release.contains("rocky")
            || os_release.contains("alma");
        let is_deb = os_release.contains("ubuntu")
            || os_release.contains("debian")
            || os_release.contains("mint")
            || os_release.contains("pop");

        if is_rpm {
            if let Some(a) = find_suffix("-linux-x86_64.rpm") {
                return Some(a);
            }
        }
        if is_deb {
            if let Some(a) = find_suffix("-linux-amd64.deb") {
                return Some(a);
            }
        }
        return find_suffix("-linux-x86_64-portable.tar.gz")
            .or_else(|| find_suffix("-linux-amd64.deb"))
            .or_else(|| find_suffix("-linux-x86_64.rpm"));
    }

    #[allow(unreachable_code)]
    None
}

pub fn parse_semver(ver: &str) -> (u32, u32, u32) {
    let clean = ver.trim().trim_start_matches('v');
    let main = clean.split('-').next().unwrap_or(clean);
    let mut parts = main.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    parse_semver(latest) > parse_semver(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison() {
        assert!(is_newer_version("0.1.1", "0.1.2"));
        assert!(is_newer_version("0.1.9", "0.1.10"));
        assert!(is_newer_version("v0.1.1", "v0.2.0"));
        assert!(!is_newer_version("0.1.1", "0.1.1"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
    }

    #[test]
    fn test_sha256_lookup() {
        let sums = "82d543f145f9b5fc6c0ed07ae726c82d230050d2abef341f259b8f71939c4211  RedLaunch-v0.1.1-linux-amd64.deb\n023e7fe0aff8ad05d549e040fce39e1386ef224b22ea7c4b2ba7197e907bab85  RedLaunch-v0.1.1-windows-x86_64-setup.exe\n";
        assert_eq!(
            parse_sha256_for_asset(sums, "RedLaunch-v0.1.1-windows-x86_64-setup.exe").as_deref(),
            Some("023e7fe0aff8ad05d549e040fce39e1386ef224b22ea7c4b2ba7197e907bab85")
        );
        assert_eq!(parse_sha256_for_asset(sums, "other.zip"), None);
    }
}
