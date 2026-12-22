use crate::instances::{InstanceConfig, InstanceManager, ModLoaderKind};
use crate::minecraft::download::{download_batch, download_file, DownloadTask, ProgressEvent};
use crate::providers::{
    CatalogItem, ContentKind, GalleryImage, ProjectDetails, ProviderKind, SearchQuery,
};
use crate::{LauncherError, LauncherPaths, Result};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use tokio::sync::mpsc::UnboundedSender;

const MODRINTH_API: &str = "https://api.modrinth.com/v2";

#[derive(Debug, Deserialize)]
struct SearchResponse {
    hits: Vec<SearchHit>,
}

#[derive(Debug, Deserialize)]
struct SearchHit {
    project_id: String,
    slug: String,
    title: String,
    description: String,
    author: String,
    downloads: u64,
    icon_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ModrinthGalleryItem {
    url: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    featured: bool,
}

#[derive(Debug, Deserialize)]
struct ProjectDetailJson {
    id: String,
    slug: String,
    title: String,
    description: String,
    #[serde(default)]
    body: String,
    downloads: u64,
    #[serde(default)]
    followers: u64,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    gallery: Vec<ModrinthGalleryItem>,
    discord_url: Option<String>,
    source_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProjectVersion {
    id: String,
    name: String,
    #[serde(default)]
    files: Vec<VersionFile>,
}

#[derive(Debug, Deserialize)]
struct VersionFile {
    url: String,
    filename: String,
    primary: bool,
    hashes: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct MrpackIndex {
    name: String,
    dependencies: HashMap<String, String>,
    files: Vec<MrpackFile>,
}

#[derive(Debug, Deserialize)]
struct MrpackFile {
    path: String,
    hashes: HashMap<String, String>,
    downloads: Vec<String>,
}

pub async fn search(client: &Client, q: &SearchQuery) -> Result<Vec<CatalogItem>> {
    let project_type = match q.kind {
        ContentKind::Mod => "mod",
        ContentKind::Modpack => "modpack",
        ContentKind::ResourcePack => "resourcepack",
        ContentKind::ShaderPack => "shader",
    };

    let mut facets = vec![format!("[\"project_type:{project_type}\"]")];
    if let Some(ver) = q.mc_version.as_deref().filter(|s| !s.trim().is_empty()) {
        facets.push(format!("[\"versions:{ver}\"]"));
    }
    if q.kind == ContentKind::Mod {
        if let Some(slug) = q.loader.and_then(|l| l.modrinth_slug()) {
            facets.push(format!("[\"categories:{slug}\"]"));
        }
    }
    let facets_json = format!("[{}]", facets.join(","));

    let resp: SearchResponse = client
        .get(format!("{MODRINTH_API}/search"))
        .query(&[
            ("query", q.query.as_str()),
            ("facets", facets_json.as_str()),
            ("limit", &q.limit.max(1).min(50).to_string()),
        ])
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    Ok(resp
        .hits
        .into_iter()
        .map(|h| CatalogItem {
            provider: ProviderKind::Modrinth,
            id: h.project_id,
            slug: h.slug,
            title: h.title,
            description: h.description,
            author: h.author,
            downloads: h.downloads,
            icon_url: h.icon_url,
            kind: q.kind,
        })
        .collect())
}

pub async fn fetch_details(
    client: &Client,
    project_id: &str,
    is_modpack: bool,
) -> Result<ProjectDetails> {
    let p: ProjectDetailJson = client
        .get(format!("{MODRINTH_API}/project/{project_id}"))
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let kind_seg = if is_modpack { "modpack" } else { "mod" };
    let recent_versions: Vec<String> = p.game_versions.into_iter().rev().take(8).collect();

    // Collect official Modrinth gallery screenshots (featured first), plus inline Markdown images
    let mut gallery_items = p.gallery;
    gallery_items.sort_by_key(|g| !g.featured);
    let mut gallery: Vec<GalleryImage> = gallery_items
        .into_iter()
        .take(10)
        .map(|g| GalleryImage {
            url: g.url,
            title: g.title.unwrap_or_default(),
        })
        .collect();

    if gallery.len() < 8 {
        for (url, alt) in extract_markdown_images(&p.body) {
            if gallery.len() >= 10 {
                break;
            }
            if !gallery.iter().any(|g| g.url == url) {
                gallery.push(GalleryImage { url, title: alt });
            }
        }
    }

    let clean_body = p
        .body
        .lines()
        .filter(|l| {
            let t = l.trim();
            !t.starts_with("![") && !t.starts_with("<img") && !t.starts_with("[![")
        })
        .take(40)
        .collect::<Vec<_>>()
        .join("\n");

    Ok(ProjectDetails {
        provider: ProviderKind::Modrinth,
        id: p.id,
        title: p.title,
        author: "Modrinth Community".to_string(),
        summary: p.description,
        body: clean_body,
        downloads: p.downloads,
        community_metric_label: format!("{} followers", p.followers),
        categories: p.categories,
        game_versions: recent_versions,
        loaders: p.loaders,
        webpage_url: format!("https://modrinth.com/{kind_seg}/{}", p.slug),
        discord_url: p.discord_url,
        source_url: p.source_url,
        icon_url: p.icon_url,
        gallery,
        is_modpack,
    })
}

fn is_badge_or_tracker_url(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    l.contains("shields.io")
        || l.contains("badgen.net")
        || l.contains("bstats.org")
        || l.contains("ko-fi.com")
        || l.contains("patreon.com")
        || l.contains("discord.com/api/guilds")
        || l.contains("badge")
        || l.ends_with(".svg")
}

fn extract_markdown_images(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i] == b'!' && bytes[i + 1] == b'[' {
            if let Some(close_br) = body[i + 2..].find("](") {
                let alt = &body[i + 2..i + 2 + close_br];
                let url_start = i + 2 + close_br + 2;
                if let Some(close_par) = body[url_start..].find(')') {
                    let raw_url = body[url_start..url_start + close_par]
                        .split_whitespace()
                        .next()
                        .unwrap_or("");
                    if (raw_url.starts_with("https://") || raw_url.starts_with("http://"))
                        && !is_badge_or_tracker_url(raw_url)
                    {
                        out.push((raw_url.to_string(), alt.trim().to_string()));
                    }
                    i = url_start + close_par + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// Downloads the latest compatible Modrinth mod, resource pack, or shader pack directly into an instance.
pub async fn install_content(
    client: &Client,
    paths: &LauncherPaths,
    instance: &InstanceConfig,
    project_id: &str,
    kind: ContentKind,
) -> Result<String> {
    let mut query_params: Vec<(&str, String)> = Vec::new();
    if kind == ContentKind::Mod {
        query_params.push(("game_versions", format!("[\"{}\"]", instance.mc_version)));
        if let Some(slug) = instance.loader.modrinth_slug() {
            query_params.push(("loaders", format!("[\"{slug}\"]")));
        }
    }

    let mut versions: Vec<ProjectVersion> = client
        .get(format!("{MODRINTH_API}/project/{project_id}/version"))
        .query(&query_params)
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    // For resource packs / shaders, prefer versions matching the instance MC version if available
    if versions.is_empty() && kind != ContentKind::Mod {
        versions = client
            .get(format!("{MODRINTH_API}/project/{project_id}/version"))
            .header("User-Agent", "RedLaunch/0.1.0")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
    }

    let ver = versions.first().ok_or_else(|| LauncherError::Provider {
        provider: "Modrinth".into(),
        message: format!(
            "No compatible {} found for MC {} ({})",
            kind.label(),
            instance.mc_version,
            instance.loader.display_name()
        ),
    })?;

    let file = ver
        .files
        .iter()
        .find(|f| f.primary)
        .or_else(|| ver.files.first())
        .ok_or_else(|| LauncherError::Provider {
            provider: "Modrinth".into(),
            message: format!("Version {} ({}) has no downloadable file", ver.name, ver.id),
        })?;

    let subdir = kind.target_subdir();
    let dest = paths
        .instance_minecraft_dir(&instance.id)
        .join(subdir)
        .join(&file.filename);
    download_file(
        client,
        &DownloadTask {
            url: file.url.clone(),
            dest,
            sha1: file.hashes.get("sha1").cloned(),
            label: file.filename.clone(),
        },
    )
    .await?;

    Ok(file.filename.clone())
}

/// Downloads a Modrinth `.mrpack` modpack and installs it as a brand new isolated instance.
pub async fn install_modpack(
    client: &Client,
    paths: &LauncherPaths,
    project_id: &str,
    custom_name: Option<String>,
    concurrency: usize,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<InstanceConfig> {
    let versions: Vec<ProjectVersion> = client
        .get(format!("{MODRINTH_API}/project/{project_id}/version"))
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let ver = versions.first().ok_or_else(|| LauncherError::Provider {
        provider: "Modrinth".into(),
        message: "No modpack versions available".into(),
    })?;

    let file = ver
        .files
        .iter()
        .find(|f| f.primary)
        .or_else(|| ver.files.first())
        .ok_or_else(|| LauncherError::Provider {
            provider: "Modrinth".into(),
            message: "Modpack version has no .mrpack file".into(),
        })?;

    let tmp_pack = paths.meta.join(&file.filename);
    download_file(
        client,
        &DownloadTask {
            url: file.url.clone(),
            dest: tmp_pack.clone(),
            sha1: file.hashes.get("sha1").cloned(),
            label: file.filename.clone(),
        },
    )
    .await?;

    let inst = install_local_mrpack(
        client,
        paths,
        &tmp_pack,
        custom_name,
        Some(project_id.to_string()),
        concurrency,
        progress_tx,
    )
    .await?;

    let _ = fs::remove_file(tmp_pack);
    Ok(inst)
}

pub async fn install_local_mrpack(
    client: &Client,
    paths: &LauncherPaths,
    mrpack_path: &std::path::Path,
    custom_name: Option<String>,
    project_id: Option<String>,
    concurrency: usize,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<InstanceConfig> {
    let archive_file = fs::File::open(mrpack_path)?;
    let mut archive = zip::ZipArchive::new(archive_file)?;
    let mut index_str = String::new();
    archive
        .by_name("modrinth.index.json")?
        .read_to_string(&mut index_str)?;
    let index: MrpackIndex = serde_json::from_str(&index_str)?;

    let mc_version = index
        .dependencies
        .get("minecraft")
        .cloned()
        .unwrap_or_else(|| "1.21.4".to_string());

    let (loader, loader_version) = if let Some(v) = index.dependencies.get("fabric-loader") {
        (ModLoaderKind::Fabric, Some(v.clone()))
    } else if let Some(v) = index.dependencies.get("quilt-loader") {
        (ModLoaderKind::Quilt, Some(v.clone()))
    } else if let Some(v) = index.dependencies.get("neoforge") {
        (ModLoaderKind::NeoForge, Some(v.clone()))
    } else if let Some(v) = index.dependencies.get("forge") {
        (ModLoaderKind::Forge, Some(v.clone()))
    } else {
        (ModLoaderKind::Vanilla, None)
    };

    let inst_mgr = InstanceManager::new(paths.clone());
    let name = custom_name.unwrap_or_else(|| index.name.clone());
    let mut inst = inst_mgr.create(name, "Modpacks".to_string(), mc_version, loader, loader_version)?;
    inst.source_provider = Some("modrinth".to_string());
    inst.source_project_id = project_id;
    inst_mgr.save(&inst)?;

    let mc_dir = paths.instance_minecraft_dir(&inst.id);

    let mut tasks = Vec::new();
    for f in index.files {
        if let Some(url) = f.downloads.first() {
            let dest = mc_dir.join(&f.path);
            tasks.push(DownloadTask {
                url: url.clone(),
                dest,
                sha1: f.hashes.get("sha1").cloned(),
                label: f.path,
            });
        }
    }
    download_batch(client, tasks, concurrency, "Modpack", progress_tx).await?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name().to_string();
        let rel = if let Some(r) = raw_name.strip_prefix("overrides/") {
            r
        } else if let Some(r) = raw_name.strip_prefix("client-overrides/") {
            r
        } else {
            continue;
        };
        if rel.is_empty() || entry.is_dir() {
            continue;
        }
        let out_path = mc_dir.join(rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(out_path)?;
        std::io::copy(&mut entry, &mut out)?;
    }

    Ok(inst)
}
