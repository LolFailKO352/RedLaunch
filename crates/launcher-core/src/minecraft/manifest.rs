use crate::{LauncherError, LauncherPaths, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::fs;

pub const MOJANG_MANIFEST_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionManifest {
    pub latest: LatestVersions,
    pub versions: Vec<VersionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatestVersions {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub version_type: String,
    pub url: String,
    pub sha1: Option<String>,
    #[serde(rename = "releaseTime")]
    pub release_time: String,
}

impl VersionManifest {
    pub async fn fetch(client: &Client, paths: &LauncherPaths) -> Result<Self> {
        let cache_file = paths.meta.join("version_manifest_v2.json");
        match client.get(MOJANG_MANIFEST_URL).send().await {
            Ok(resp) if resp.status().is_success() => {
                let text = resp.text().await?;
                let manifest: Self = serde_json::from_str(&text)?;
                let _ = fs::write(&cache_file, &text);
                Ok(manifest)
            }
            _ if cache_file.exists() => {
                let raw = fs::read_to_string(&cache_file)?;
                Ok(serde_json::from_str(&raw)?)
            }
            Ok(resp) => Err(LauncherError::Version(format!(
                "Mojang manifest HTTP {}",
                resp.status()
            ))),
            Err(e) => Err(LauncherError::Http(e)),
        }
    }

    pub fn find(&self, id: &str) -> Option<&VersionEntry> {
        self.versions.iter().find(|v| v.id == id)
    }

    pub fn releases(&self) -> Vec<&VersionEntry> {
        self.versions
            .iter()
            .filter(|v| v.version_type == "release")
            .collect()
    }
}
