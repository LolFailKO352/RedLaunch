use crate::providers::{CatalogItem, ContentKind, ProviderKind, SearchQuery};
use crate::{LauncherError, Result};
use reqwest::Client;
use serde::Deserialize;

/// CurseForge Core API v1 search (requires user-configured `x-api-key`).
pub async fn search_curseforge(
    client: &Client,
    api_key: &str,
    q: &SearchQuery,
) -> Result<Vec<CatalogItem>> {
    if api_key.trim().is_empty() {
        return Err(LauncherError::Provider {
            provider: "CurseForge".into(),
            message: "CurseForge API key is not set. Add your API key in Settings to search CurseForge.".into(),
        });
    }

    let class_id = match q.kind {
        ContentKind::Mod => "6",
        ContentKind::Modpack => "4471",
    };

    let mut params = vec![
        ("gameId", "432".to_string()),
        ("classId", class_id.to_string()),
        ("searchFilter", q.query.clone()),
        ("pageSize", q.limit.max(1).min(50).to_string()),
    ];
    if let Some(ver) = q.mc_version.as_deref().filter(|s| !s.is_empty()) {
        params.push(("gameVersion", ver.to_string()));
    }

    let val: serde_json::Value = client
        .get("https://api.curseforge.com/v1/mods/search")
        .header("x-api-key", api_key.trim())
        .query(&params)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut items = Vec::new();
    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
        for m in arr {
            let id = m.get("id").and_then(|v| v.as_u64()).unwrap_or(0).to_string();
            let slug = m.get("slug").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let title = m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let description = m.get("summary").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let downloads = m.get("downloadCount").and_then(|v| v.as_u64()).unwrap_or(0);
            let author = m
                .get("authors")
                .and_then(|a| a.as_array())
                .and_then(|a| a.first())
                .and_then(|a| a.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown")
                .to_string();
            let icon_url = m
                .get("logo")
                .and_then(|l| l.get("thumbnailUrl"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            items.push(CatalogItem {
                provider: ProviderKind::CurseForge,
                id,
                slug,
                title,
                description,
                author,
                downloads,
                icon_url,
                kind: q.kind,
            });
        }
    }
    Ok(items)
}

/// FTB Modpacks API search (`api.modpacks.ch`).
pub async fn search_ftb(client: &Client, q: &SearchQuery) -> Result<Vec<CatalogItem>> {
    let term = if q.query.trim().is_empty() {
        "a"
    } else {
        q.query.trim()
    };
    let url = format!(
        "https://api.modpacks.ch/public/modpack/search/{}?term={}",
        q.limit.max(1).min(20),
        urlencoding::encode(term)
    );
    let val: serde_json::Value = client
        .get(&url)
        .header("User-Agent", "MinecraftRustLauncher/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::new();
    if let Some(packs) = val.get("packs").and_then(|v| v.as_array()) {
        for pid in packs.iter().take(10) {
            if let Some(id_num) = pid.as_u64() {
                if let Ok(resp) = client
                    .get(format!("https://api.modpacks.ch/public/modpack/{id_num}"))
                    .header("User-Agent", "MinecraftRustLauncher/0.1.0")
                    .send()
                    .await
                {
                    if let Ok(pack) = resp.json::<serde_json::Value>().await {
                        let title = pack.get("name").and_then(|v| v.as_str()).unwrap_or("FTB Pack").to_string();
                        let desc = pack.get("synopsis").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let installs = pack.get("installs").and_then(|v| v.as_u64()).unwrap_or(0);
                        out.push(CatalogItem {
                            provider: ProviderKind::Ftb,
                            id: id_num.to_string(),
                            slug: id_num.to_string(),
                            title,
                            description: desc,
                            author: "FTB".to_string(),
                            downloads: installs,
                            icon_url: None,
                            kind: ContentKind::Modpack,
                        });
                    }
                }
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
struct AtlPack {
    id: u64,
    name: String,
    #[serde(rename = "safeName", default)]
    safe_name: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "type", default)]
    pack_type: String,
}

/// ATLauncher public packs manifest search.
pub async fn search_atlauncher(client: &Client, q: &SearchQuery) -> Result<Vec<CatalogItem>> {
    let url = "https://download.nodecdn.net/containers/atl/launcher/json/packsnew.json";
    let packs: Vec<AtlPack> = client
        .get(url)
        .header("User-Agent", "MinecraftRustLauncher/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let needle = q.query.trim().to_ascii_lowercase();
    Ok(packs
        .into_iter()
        .filter(|p| p.pack_type == "public")
        .filter(|p| {
            needle.is_empty()
                || p.name.to_ascii_lowercase().contains(&needle)
                || p.description.to_ascii_lowercase().contains(&needle)
        })
        .take(q.limit.max(1).min(50))
        .map(|p| CatalogItem {
            provider: ProviderKind::AtLauncher,
            id: p.id.to_string(),
            slug: p.safe_name,
            title: p.name,
            description: p.description,
            author: "ATLauncher".to_string(),
            downloads: 0,
            icon_url: None,
            kind: ContentKind::Modpack,
        })
        .collect())
}

/// Technic Platform API search.
pub async fn search_technic(client: &Client, q: &SearchQuery) -> Result<Vec<CatalogItem>> {
    let term = if q.query.trim().is_empty() {
        "tekkit"
    } else {
        q.query.trim()
    };
    let url = format!(
        "https://api.technicpack.net/search?build=launcher&q={}",
        urlencoding::encode(term)
    );
    let val: serde_json::Value = client
        .get(&url)
        .header("User-Agent", "MinecraftRustLauncher/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut out = Vec::new();
    if let Some(arr) = val.get("modpacks").and_then(|v| v.as_array()) {
        for m in arr.iter().take(q.limit.max(1).min(50)) {
            let slug = m.get("slug").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let title = m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let icon_url = m.get("iconUrl").and_then(|v| v.as_str()).map(|s| s.to_string());
            out.push(CatalogItem {
                provider: ProviderKind::Technic,
                id: slug.clone(),
                slug,
                title,
                description: "Technic Platform Modpack".to_string(),
                author: "Technic".to_string(),
                downloads: 0,
                icon_url,
                kind: ContentKind::Modpack,
            });
        }
    }
    Ok(out)
}
