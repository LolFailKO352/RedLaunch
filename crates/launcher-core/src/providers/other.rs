use crate::config::LauncherConfig;
use crate::instances::{InstanceConfig, InstanceManager, ModLoaderKind};
use crate::minecraft::download::{download_batch, download_file, DownloadTask, ProgressEvent};
use crate::providers::{
    BlockedMod, CatalogItem, ContentKind, GalleryImage, ModpackInstallResult, ProjectDetails,
    ProviderKind, SearchQuery,
};
use crate::{LauncherError, LauncherPaths, Result};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use std::fs;
use std::io::Read;
use tokio::sync::mpsc::UnboundedSender;

fn ensure_cf_configured(cfg: &LauncherConfig) -> Result<()> {
    if cfg.is_curseforge_configured() {
        Ok(())
    } else {
        Err(LauncherError::Provider {
            provider: "CurseForge".into(),
            message: "CurseForge isn't enabled in this build yet. Try Modrinth instead, import a downloaded .zip pack, or add a CurseForge API key / proxy in Settings → Advanced.".into(),
        })
    }
}

fn cf_request(client: &Client, cfg: &LauncherConfig, path: &str, post: bool) -> Result<RequestBuilder> {
    if let Some(proxy) = cfg.effective_cf_proxy_url() {
        let url = format!("{proxy}{path}");
        let req = if post { client.post(url) } else { client.get(url) };
        return Ok(req.header("User-Agent", "RedLaunch/0.1.4"));
    }
    if let Some(key) = cfg.effective_cf_api_key() {
        let url = format!("https://api.curseforge.com{path}");
        let req = if post { client.post(url) } else { client.get(url) };
        return Ok(req
            .header("x-api-key", key)
            .header("User-Agent", "RedLaunch/0.1.4"));
    }
    ensure_cf_configured(cfg)?;
    unreachable!()
}

/// CurseForge Core API v1 search.
pub async fn search_curseforge(
    client: &Client,
    cfg: &LauncherConfig,
    q: &SearchQuery,
) -> Result<Vec<CatalogItem>> {
    let class_id = match q.kind {
        ContentKind::Mod => "6",
        ContentKind::Modpack => "4471",
        ContentKind::ResourcePack => "12",
        ContentKind::ShaderPack => "6552",
    };

    let mut params = vec![
        ("gameId", "432".to_string()),
        ("classId", class_id.to_string()),
        ("searchFilter", q.query.clone()),
        ("pageSize", q.limit.max(1).min(50).to_string()),
        ("sortField", "2".to_string()),
        ("sortOrder", "desc".to_string()),
    ];
    if let Some(ver) = q.mc_version.as_deref().filter(|s| !s.is_empty()) {
        params.push(("gameVersion", ver.to_string()));
    }
    if q.kind == ContentKind::Mod {
        let loader_type = match q.loader {
            Some(ModLoaderKind::Forge) => Some("1"),
            Some(ModLoaderKind::Fabric) => Some("4"),
            Some(ModLoaderKind::Quilt) => Some("5"),
            Some(ModLoaderKind::NeoForge) => Some("6"),
            _ => None,
        };
        if let Some(lt) = loader_type {
            params.push(("modLoaderType", lt.to_string()));
        }
    }

    let resp = cf_request(client, cfg, "/v1/mods/search", false)?
        .query(&params)
        .send()
        .await?;

    if resp.status() == reqwest::StatusCode::FORBIDDEN {
        return Err(LauncherError::Provider {
            provider: "CurseForge".into(),
            message: "CurseForge search is currently awaiting CurseForge API approval. You can still import downloaded CurseForge .zip modpacks, or browse on Modrinth in the meantime.".into(),
        });
    }

    let val: serde_json::Value = resp.error_for_status()?.json().await?;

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

pub async fn fetch_curseforge_details(
    client: &Client,
    cfg: &LauncherConfig,
    project_id: &str,
    is_modpack: bool,
) -> Result<ProjectDetails> {
    let val: serde_json::Value = cf_request(client, cfg, &format!("/v1/mods/{project_id}"), false)?
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let d = val.get("data").ok_or_else(|| LauncherError::Provider {
        provider: "CurseForge".into(),
        message: "Missing data in CurseForge response".into(),
    })?;

    let title = d.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let summary = d.get("summary").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let downloads = d.get("downloadCount").and_then(|v| v.as_u64()).unwrap_or(0);
    let thumbs = d.get("thumbsUpCount").and_then(|v| v.as_u64()).unwrap_or(0);
    let author = d
        .get("authors")
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
        .and_then(|a| a.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let webpage_url = d
        .get("links")
        .and_then(|l| l.get("websiteUrl"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://www.curseforge.com/minecraft")
        .to_string();
    let source_url = d
        .get("links")
        .and_then(|l| l.get("sourceUrl"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let categories = d
        .get("categories")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.get("name").and_then(|v| v.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let icon_url = d
        .get("logo")
        .and_then(|l| l.get("url"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let gallery: Vec<GalleryImage> = d
        .get("screenshots")
        .and_then(|s| s.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| {
                    let url = x.get("url").and_then(|v| v.as_str())?.trim();
                    if url.is_empty() {
                        return None;
                    }
                    let title = x.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    Some(GalleryImage {
                        url: url.to_string(),
                        title,
                    })
                })
                .take(10)
                .collect()
        })
        .unwrap_or_default();

    Ok(ProjectDetails {
        provider: ProviderKind::CurseForge,
        id: project_id.to_string(),
        title,
        author,
        summary: summary.clone(),
        body: summary,
        downloads,
        community_metric_label: format!("{thumbs} thumbs up"),
        categories,
        game_versions: Vec::new(),
        loaders: Vec::new(),
        webpage_url,
        discord_url: None,
        source_url,
        icon_url,
        gallery,
        is_modpack,
    })
}

pub async fn install_curseforge_content(
    client: &Client,
    cfg: &LauncherConfig,
    paths: &LauncherPaths,
    instance: &InstanceConfig,
    project_id: &str,
    kind: ContentKind,
) -> Result<String> {
    if kind == ContentKind::Mod && instance.loader == ModLoaderKind::Vanilla {
        return Err(LauncherError::Provider {
            provider: "CurseForge".into(),
            message: format!(
                "'{}' uses Vanilla — mods require Fabric, Quilt, Forge, or NeoForge. Change its Mod Loader in Edit Instance Settings first.",
                instance.name
            ),
        });
    }

    let mut params = vec![("gameVersion", instance.mc_version.clone()), ("pageSize", "10".to_string())];
    if kind == ContentKind::Mod {
        let loader_type = match instance.loader {
            ModLoaderKind::Forge => Some("1"),
            ModLoaderKind::Fabric => Some("4"),
            ModLoaderKind::Quilt => Some("5"),
            ModLoaderKind::NeoForge => Some("6"),
            _ => None,
        };
        if let Some(lt) = loader_type {
            params.push(("modLoaderType", lt.to_string()));
        }
    }

    let mut val: serde_json::Value =
        cf_request(client, cfg, &format!("/v1/mods/{project_id}/files"), false)?
            .query(&params)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

    let empty = val
        .get("data")
        .and_then(|v| v.as_array())
        .map(|a| a.is_empty())
        .unwrap_or(true);

    if empty && kind != ContentKind::Mod {
        val = cf_request(client, cfg, &format!("/v1/mods/{project_id}/files"), false)?
            .query(&[("pageSize", "10")])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
    }

    let file = val
        .get("data")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| LauncherError::Provider {
            provider: "CurseForge".into(),
            message: format!(
                "No compatible CurseForge {} found for MC {} ({})",
                kind.label(),
                instance.mc_version,
                instance.loader.display_name()
            ),
        })?;

    let fname = file.get("fileName").and_then(|v| v.as_str()).unwrap_or("content.zip").to_string();
    let dl_url = file
        .get("downloadUrl")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| LauncherError::Provider {
            provider: "CurseForge".into(),
            message: format!(
                "Author disabled 3rd-party downloads for '{fname}'. Open the project webpage to download it manually."
            ),
        })?;

    let dest = paths
        .instance_minecraft_dir(&instance.id)
        .join(kind.target_subdir())
        .join(&fname);
    download_file(
        client,
        &DownloadTask {
            url: dl_url.to_string(),
            dest,
            sha1: None,
            label: fname.clone(),
        },
    )
    .await?;

    Ok(fname)
}

#[derive(Debug, Deserialize)]
struct CfManifest {
    name: String,
    minecraft: CfManifestMc,
    #[serde(default)]
    overrides: Option<String>,
    #[serde(default)]
    files: Vec<CfManifestFile>,
}

#[derive(Debug, Deserialize)]
struct CfManifestMc {
    version: String,
    #[serde(rename = "modLoaders", default)]
    mod_loaders: Vec<CfModLoader>,
}

#[derive(Debug, Deserialize)]
struct CfModLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Debug, Deserialize)]
struct CfManifestFile {
    #[allow(dead_code)]
    #[serde(rename = "projectID")]
    project_id: u64,
    #[serde(rename = "fileID")]
    file_id: u64,
}

pub async fn install_curseforge_modpack(
    client: &Client,
    cfg: &LauncherConfig,
    paths: &LauncherPaths,
    project_id: &str,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<ModpackInstallResult> {
    let val: serde_json::Value =
        cf_request(client, cfg, &format!("/v1/mods/{project_id}/files"), false)?
            .query(&[("pageSize", "5")])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

    let file = val
        .get("data")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| LauncherError::Provider {
            provider: "CurseForge".into(),
            message: "No CurseForge modpack files found".into(),
        })?;

    let dl_url = file
        .get("downloadUrl")
        .and_then(|v| v.as_str())
        .ok_or_else(|| LauncherError::Provider {
            provider: "CurseForge".into(),
            message: "Modpack download URL is blocked by author".into(),
        })?;
    let fname = file
        .get("fileName")
        .and_then(|v| v.as_str())
        .unwrap_or("modpack.zip");

    let tmp_zip = paths.meta.join(fname);
    download_file(
        client,
        &DownloadTask {
            url: dl_url.to_string(),
            dest: tmp_zip.clone(),
            sha1: None,
            label: fname.to_string(),
        },
    )
    .await?;

    let res = install_local_curseforge_modpack(
        client,
        cfg,
        paths,
        &tmp_zip,
        None,
        Some(project_id.to_string()),
        progress_tx,
    )
    .await;

    let _ = fs::remove_file(tmp_zip);
    res
}

pub async fn install_local_curseforge_modpack(
    client: &Client,
    cfg: &LauncherConfig,
    paths: &LauncherPaths,
    zip_path: &std::path::Path,
    custom_name: Option<String>,
    project_id: Option<String>,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<ModpackInstallResult> {
    // Check CurseForge credentials/proxy BEFORE creating an instance directory
    // so we never leave behind a broken empty instance.
    ensure_cf_configured(cfg)?;

    let archive_file = fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(archive_file)?;
    let mut manifest_str = String::new();
    archive.by_name("manifest.json")?.read_to_string(&mut manifest_str)?;
    let manifest: CfManifest = serde_json::from_str(&manifest_str)?;

    let primary_loader = manifest
        .minecraft
        .mod_loaders
        .iter()
        .find(|l| l.primary)
        .or_else(|| manifest.minecraft.mod_loaders.first());

    let (loader, loader_ver) = if let Some(l) = primary_loader {
        if let Some(v) = l.id.strip_prefix("neoforge-") {
            (ModLoaderKind::NeoForge, Some(v.to_string()))
        } else if let Some(v) = l.id.strip_prefix("forge-") {
            (ModLoaderKind::Forge, Some(v.to_string()))
        } else if let Some(v) = l.id.strip_prefix("fabric-") {
            (ModLoaderKind::Fabric, Some(v.to_string()))
        } else if let Some(v) = l.id.strip_prefix("quilt-") {
            (ModLoaderKind::Quilt, Some(v.to_string()))
        } else {
            (ModLoaderKind::Vanilla, None)
        }
    } else {
        (ModLoaderKind::Vanilla, None)
    };

    let inst_mgr = InstanceManager::new(paths.clone());
    let name = custom_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| manifest.name.clone());
    let mut inst = inst_mgr.create_unique(
        name,
        "CurseForge".to_string(),
        manifest.minecraft.version.clone(),
        loader,
        loader_ver,
    )?;
    inst.source_provider = Some("curseforge".to_string());
    inst.source_project_id = project_id;
    inst_mgr.save(&inst)?;

    let mc_dir = paths.instance_minecraft_dir(&inst.id);
    let mods_dir = mc_dir.join("mods");
    fs::create_dir_all(&mods_dir)?;

    // Batch resolve file metadata via POST /v1/mods/files
    let file_ids: Vec<u64> = manifest.files.iter().map(|f| f.file_id).collect();
    let mut tasks = Vec::new();
    let mut blocked_mods = Vec::new();

    for chunk in file_ids.chunks(50) {
        let resp: serde_json::Value = cf_request(client, cfg, "/v1/mods/files", true)?
            .json(&serde_json::json!({ "fileIds": chunk }))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        if let Some(arr) = resp.get("data").and_then(|v| v.as_array()) {
            for item in arr {
                let mod_id = item.get("modId").and_then(|v| v.as_u64()).unwrap_or(0);
                let fid = item.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                let fname = item
                    .get("fileName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("mod.jar")
                    .to_string();
                if let Some(url) = item.get("downloadUrl").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    tasks.push(DownloadTask {
                        url: url.to_string(),
                        dest: mods_dir.join(&fname),
                        sha1: None,
                        label: fname,
                    });
                } else {
                    blocked_mods.push(BlockedMod {
                        name: fname,
                        url: format!("https://www.curseforge.com/minecraft/mc-mods/{mod_id}/files/{fid}"),
                    });
                }
            }
        }
    }

    download_batch(client, tasks, cfg.max_concurrent_downloads, "CurseForge Pack", progress_tx).await?;

    // Extract overrides/
    let ov_prefix = format!("{}/", manifest.overrides.as_deref().unwrap_or("overrides").trim_end_matches('/'));
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name().to_string();
        if let Some(rel) = raw_name.strip_prefix(&ov_prefix) {
            if rel.is_empty() || entry.is_dir() {
                continue;
            }
            let out_path = mc_dir.join(rel);
            if let Some(p) = out_path.parent() {
                fs::create_dir_all(p)?;
            }
            let mut out = fs::File::create(out_path)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }

    Ok(ModpackInstallResult {
        instance: inst,
        blocked_mods,
    })
}

// ===== FTB (api.modpacks.ch) =====

pub async fn search_ftb(client: &Client, q: &SearchQuery) -> Result<Vec<CatalogItem>> {
    let trimmed = q.query.trim();
    let limit = q.limit.max(1).min(20);
    // api.modpacks.ch rejects search terms shorter than 3 chars with "Search term too short."
    // Use the popular-installs endpoint when the query is blank or too short.
    let url = if trimmed.len() < 3 {
        format!("https://api.modpacks.ch/public/modpack/popular/installs/{limit}")
    } else {
        format!(
            "https://api.modpacks.ch/public/modpack/search/{limit}?term={}",
            urlencoding::encode(trimmed)
        )
    };
    let val: serde_json::Value = client
        .get(&url)
        .header("User-Agent", "RedLaunch/0.1.4")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    if val.get("status").and_then(|v| v.as_str()) == Some("error") {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("FTB returned an error response");
        return Err(LauncherError::Provider {
            provider: "FTB".into(),
            message: msg.to_string(),
        });
    }

    let mut out = Vec::new();
    if let Some(packs) = val.get("packs").and_then(|v| v.as_array()) {
        for pid in packs.iter().take(12) {
            if let Some(id_num) = pid.as_u64() {
                if let Ok(resp) = client
                    .get(format!("https://api.modpacks.ch/public/modpack/{id_num}"))
                    .header("User-Agent", "RedLaunch/0.1.0")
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

pub async fn fetch_ftb_details(client: &Client, project_id: &str) -> Result<ProjectDetails> {
    let pack: serde_json::Value = client
        .get(format!("https://api.modpacks.ch/public/modpack/{project_id}"))
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let title = pack.get("name").and_then(|v| v.as_str()).unwrap_or("FTB Pack").to_string();
    let summary = pack.get("synopsis").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let body = pack.get("description").and_then(|v| v.as_str()).unwrap_or(&summary).to_string();
    let installs = pack.get("installs").and_then(|v| v.as_u64()).unwrap_or(0);
    let plays = pack.get("plays").and_then(|v| v.as_u64()).unwrap_or(0);
    let tags = pack
        .get("tags")
        .and_then(|t| t.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.get("name").and_then(|v| v.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut icon_url = None;
    let mut gallery = Vec::new();
    if let Some(art) = pack.get("art").and_then(|a| a.as_array()) {
        for item in art {
            let Some(url) = item.get("url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
                continue;
            };
            let kind = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if kind == "square" && icon_url.is_none() {
                icon_url = Some(url.to_string());
            } else {
                gallery.push(GalleryImage {
                    url: url.to_string(),
                    title: if kind.is_empty() { title.clone() } else { format!("{title} ({kind})") },
                });
            }
        }
    }

    Ok(ProjectDetails {
        provider: ProviderKind::Ftb,
        id: project_id.to_string(),
        title,
        author: "Feed The Beast".to_string(),
        summary,
        body,
        downloads: installs,
        community_metric_label: format!("{plays} plays"),
        categories: tags,
        game_versions: Vec::new(),
        loaders: Vec::new(),
        webpage_url: format!("https://www.feed-the-beast.com/modpacks/{project_id}"),
        discord_url: None,
        source_url: None,
        icon_url,
        gallery,
        is_modpack: true,
    })
}

pub async fn install_ftb_modpack(
    client: &Client,
    paths: &LauncherPaths,
    project_id: &str,
    concurrency: usize,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<InstanceConfig> {
    let pack: serde_json::Value = client
        .get(format!("https://api.modpacks.ch/public/modpack/{project_id}"))
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let pack_name = pack.get("name").and_then(|v| v.as_str()).unwrap_or("FTB Pack").to_string();
    let latest_ver_id = pack
        .get("versions")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.last())
        .and_then(|v| v.get("id"))
        .and_then(|v| v.as_u64())
        .ok_or_else(|| LauncherError::Provider {
            provider: "FTB".into(),
            message: "No downloadable version found for this FTB pack".into(),
        })?;

    let ver: serde_json::Value = client
        .get(format!("https://api.modpacks.ch/public/modpack/{project_id}/{latest_ver_id}"))
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut mc_version = "1.21.1".to_string();
    let mut loader = ModLoaderKind::Vanilla;
    let mut loader_ver: Option<String> = None;

    if let Some(targets) = ver.get("targets").and_then(|v| v.as_array()) {
        for t in targets {
            let tname = t.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let tver = t.get("version").and_then(|v| v.as_str()).unwrap_or("");
            match tname {
                "minecraft" => mc_version = tver.to_string(),
                "fabric" => {
                    loader = ModLoaderKind::Fabric;
                    loader_ver = Some(tver.to_string());
                }
                "quilt" => {
                    loader = ModLoaderKind::Quilt;
                    loader_ver = Some(tver.to_string());
                }
                "neoforge" => {
                    loader = ModLoaderKind::NeoForge;
                    loader_ver = Some(tver.to_string());
                }
                "forge" => {
                    loader = ModLoaderKind::Forge;
                    loader_ver = Some(tver.to_string());
                }
                _ => {}
            }
        }
    }

    let inst_mgr = InstanceManager::new(paths.clone());
    let mut inst = inst_mgr.create(pack_name, "FTB".to_string(), mc_version, loader, loader_ver)?;
    inst.source_provider = Some("ftb".to_string());
    inst.source_project_id = Some(project_id.to_string());
    inst_mgr.save(&inst)?;

    let mc_dir = paths.instance_minecraft_dir(&inst.id);
    let mut tasks = Vec::new();
    if let Some(files) = ver.get("files").and_then(|v| v.as_array()) {
        for f in files {
            let url = f.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let rel_path = f.get("path").and_then(|v| v.as_str()).unwrap_or("").trim_start_matches("./");
            let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let sha1 = f.get("sha1").and_then(|v| v.as_str()).map(str::to_string);
            if url.is_empty() || name.is_empty() {
                continue;
            }
            let dest = mc_dir.join(rel_path).join(name);
            tasks.push(DownloadTask {
                url: url.to_string(),
                dest,
                sha1,
                label: name.to_string(),
            });
        }
    }

    download_batch(client, tasks, concurrency, "FTB Pack", progress_tx).await?;
    Ok(inst)
}

// ===== ATLauncher =====

#[derive(Debug, Deserialize)]
struct AtlPack {
    #[allow(dead_code)]
    id: u64,
    name: String,
    #[serde(rename = "safeName", default)]
    safe_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "type", default)]
    pack_type: Option<String>,
    #[serde(default)]
    versions: Vec<AtlVersion>,
}

impl AtlPack {
    fn resolved_safe_name(&self) -> String {
        if let Some(s) = self.safe_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return s.to_string();
        }
        self.name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect()
    }

    fn description_text(&self) -> &str {
        self.description.as_deref().unwrap_or("")
    }

    fn icon_url(&self) -> String {
        format!(
            "https://download.nodecdn.net/containers/atl/launcher/images/{}.png",
            self.resolved_safe_name().to_ascii_lowercase()
        )
    }
}

#[derive(Debug, Deserialize)]
struct AtlVersion {
    version: String,
    minecraft: String,
}

async fn fetch_atl_catalog(client: &Client) -> Result<Vec<AtlPack>> {
    let url = "https://download.nodecdn.net/containers/atl/launcher/json/packsnew.json";
    let packs: Vec<AtlPack> = client
        .get(url)
        .header("User-Agent", "RedLaunch/0.1.4")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(packs)
}

pub async fn search_atlauncher(client: &Client, q: &SearchQuery) -> Result<Vec<CatalogItem>> {
    let packs = fetch_atl_catalog(client).await?;
    let needle = q.query.trim().to_ascii_lowercase();
    Ok(packs
        .into_iter()
        .filter(|p| p.pack_type.as_deref() == Some("public") && !p.versions.is_empty())
        .filter(|p| {
            needle.is_empty()
                || p.name.to_ascii_lowercase().contains(&needle)
                || p.description_text().to_ascii_lowercase().contains(&needle)
        })
        .take(q.limit.max(1).min(50))
        .map(|p| {
            let safe = p.resolved_safe_name();
            let icon = p.icon_url();
            let desc = p.description_text().to_string();
            CatalogItem {
                provider: ProviderKind::AtLauncher,
                id: safe.clone(),
                slug: safe,
                title: p.name,
                description: desc,
                author: "ATLauncher".to_string(),
                downloads: 0,
                icon_url: Some(icon),
                kind: ContentKind::Modpack,
            }
        })
        .collect())
}

pub async fn fetch_atlauncher_details(client: &Client, safe_name: &str) -> Result<ProjectDetails> {
    let packs = fetch_atl_catalog(client).await?;
    let p = packs
        .into_iter()
        .find(|p| p.resolved_safe_name() == safe_name)
        .ok_or_else(|| LauncherError::Provider {
            provider: "ATLauncher".into(),
            message: format!("ATLauncher pack '{safe_name}' not found"),
        })?;

    let safe = p.resolved_safe_name();
    let vers: Vec<String> = p.versions.iter().take(6).map(|v| v.minecraft.clone()).collect();
    let atl_img = p.icon_url();
    let desc = p.description_text().to_string();
    Ok(ProjectDetails {
        provider: ProviderKind::AtLauncher,
        id: safe.clone(),
        title: p.name.clone(),
        author: "ATLauncher Community".to_string(),
        summary: desc.clone(),
        body: desc,
        downloads: 0,
        community_metric_label: format!("{} versions", p.versions.len()),
        categories: vec!["ATLauncher".to_string()],
        game_versions: vers,
        loaders: Vec::new(),
        webpage_url: format!("https://atlauncher.com/pack/{safe}"),
        discord_url: None,
        source_url: None,
        icon_url: Some(atl_img.clone()),
        gallery: vec![GalleryImage {
            url: atl_img,
            title: p.name,
        }],
        is_modpack: true,
    })
}

pub async fn install_atlauncher_modpack(
    client: &Client,
    paths: &LauncherPaths,
    safe_name: &str,
    concurrency: usize,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<InstanceConfig> {
    let packs = fetch_atl_catalog(client).await?;
    let p = packs
        .into_iter()
        .find(|p| p.resolved_safe_name() == safe_name)
        .ok_or_else(|| LauncherError::Provider {
            provider: "ATLauncher".into(),
            message: format!("ATLauncher pack '{safe_name}' not found"),
        })?;
    let safe = p.resolved_safe_name();
    let latest = p.versions.first().ok_or_else(|| LauncherError::Provider {
        provider: "ATLauncher".into(),
        message: "No published versions for this ATLauncher pack".into(),
    })?;

    let cfg_url = format!(
        "https://download.nodecdn.net/containers/atl/packs/{safe}/versions/{}/Configs.json",
        urlencoding::encode(&latest.version)
    );
    let cfg_json: serde_json::Value = client
        .get(&cfg_url)
        .header("User-Agent", "RedLaunch/0.1.4")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let loader_type = cfg_json
        .get("loader")
        .and_then(|l| l.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("vanilla");
    let loader = ModLoaderKind::from_label(loader_type);
    let loader_ver = cfg_json
        .get("loader")
        .and_then(|l| l.get("metadata"))
        .and_then(|m| m.get("version"))
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let inst_mgr = InstanceManager::new(paths.clone());
    let mut inst = inst_mgr.create_unique(
        p.name.clone(),
        "ATLauncher".to_string(),
        latest.minecraft.clone(),
        loader,
        loader_ver,
    )?;
    inst.source_provider = Some("atlauncher".to_string());
    inst.source_project_id = Some(safe);
    inst_mgr.save(&inst)?;

    let mods_dir = paths.instance_minecraft_dir(&inst.id).join("mods");
    fs::create_dir_all(&mods_dir)?;

    let mut tasks = Vec::new();
    if let Some(mods) = cfg_json.get("mods").and_then(|v| v.as_array()) {
        for m in mods {
            let dl_type = m.get("download").and_then(|v| v.as_str()).unwrap_or("");
            let url = m.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let file = m.get("file").and_then(|v| v.as_str()).unwrap_or("");
            if file.is_empty() || url.is_empty() {
                continue;
            }
            let full_url = if dl_type == "server" {
                format!("https://download.nodecdn.net/containers/atl/{url}")
            } else if dl_type == "direct" && url.starts_with("http") {
                url.to_string()
            } else {
                continue;
            };
            tasks.push(DownloadTask {
                url: full_url,
                dest: mods_dir.join(file),
                sha1: None,
                label: file.to_string(),
            });
        }
    }

    download_batch(client, tasks, concurrency, "ATLauncher Pack", progress_tx).await?;
    Ok(inst)
}

// ===== Technic =====

pub async fn search_technic(client: &Client, q: &SearchQuery) -> Result<Vec<CatalogItem>> {
    let term = if q.query.trim().is_empty() { "tekkit" } else { q.query.trim() };
    let url = format!(
        "https://api.technicpack.net/search?build=launcher&q={}",
        urlencoding::encode(term)
    );
    let val: serde_json::Value = client
        .get(&url)
        .header("User-Agent", "RedLaunch/0.1.0")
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

pub async fn fetch_technic_details(client: &Client, slug: &str) -> Result<ProjectDetails> {
    let url = format!("https://api.technicpack.net/modpack/{slug}?build=launcher");
    let v: serde_json::Value = client
        .get(&url)
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let title = v.get("displayName").and_then(|x| x.as_str()).unwrap_or(slug).to_string();
    let author = v.get("user").and_then(|x| x.as_str()).unwrap_or("Technic").to_string();
    let desc = v.get("description").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let installs = v.get("installs").and_then(|x| x.as_u64()).unwrap_or(0);
    let ratings = v.get("ratings").and_then(|x| x.as_u64()).unwrap_or(0);
    let runs = v.get("runs").and_then(|x| x.as_u64()).unwrap_or(0);
    let mc = v.get("minecraft").and_then(|x| x.as_str()).unwrap_or("").to_string();

    let icon_url = v
        .get("icon")
        .and_then(|x| x.get("url"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut gallery = Vec::new();
    for (field, label) in [("background", "Showcase"), ("logo", "Banner")] {
        if let Some(u) = v
            .get(field)
            .and_then(|x| x.get("url"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
        {
            gallery.push(GalleryImage {
                url: u.to_string(),
                title: format!("{title} — {label}"),
            });
        }
    }

    Ok(ProjectDetails {
        provider: ProviderKind::Technic,
        id: slug.to_string(),
        title,
        author,
        summary: desc.clone(),
        body: desc,
        downloads: installs,
        community_metric_label: format!("{ratings} likes • {runs} runs"),
        categories: vec!["Technic".to_string()],
        game_versions: if mc.is_empty() { Vec::new() } else { vec![mc] },
        loaders: Vec::new(),
        webpage_url: format!("https://www.technicpack.net/modpack/{slug}"),
        discord_url: None,
        source_url: None,
        icon_url,
        gallery,
        is_modpack: true,
    })
}

pub async fn install_technic_modpack(
    client: &Client,
    paths: &LauncherPaths,
    slug: &str,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<InstanceConfig> {
    let url = format!("https://api.technicpack.net/modpack/{slug}?build=launcher");
    let v: serde_json::Value = client
        .get(&url)
        .header("User-Agent", "RedLaunch/0.1.0")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let title = v.get("displayName").and_then(|x| x.as_str()).unwrap_or(slug).to_string();
    let mc = v.get("minecraft").and_then(|x| x.as_str()).unwrap_or("1.12.2").to_string();
    let zip_url = v
        .get("url")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| LauncherError::Provider {
            provider: "Technic".into(),
            message: "This Technic pack uses Solder (multi-zip) format — Solder installer coming next; single-zip Technic packs install directly now.".into(),
        })?;

    if let Some(tx) = progress_tx {
        let _ = tx.send(ProgressEvent {
            stage: "Technic Pack".into(),
            current: 0,
            total: 1,
            message: format!("Downloading {title}..."),
        });
    }

    let tmp_zip = paths.meta.join(format!("technic_{slug}.zip"));
    download_file(
        client,
        &DownloadTask {
            url: zip_url.to_string(),
            dest: tmp_zip.clone(),
            sha1: None,
            label: title.clone(),
        },
    )
    .await?;

    let inst_mgr = InstanceManager::new(paths.clone());
    let mut inst = inst_mgr.create(title, "Technic".to_string(), mc, ModLoaderKind::Forge, None)?;
    inst.source_provider = Some("technic".to_string());
    inst.source_project_id = Some(slug.to_string());
    inst_mgr.save(&inst)?;

    let mc_dir = paths.instance_minecraft_dir(&inst.id);
    let archive_file = fs::File::open(&tmp_zip)?;
    let mut archive = zip::ZipArchive::new(archive_file)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_string();
        if entry.is_dir() || name.contains("..") {
            continue;
        }
        let out_path = mc_dir.join(&name);
        if let Some(p) = out_path.parent() {
            fs::create_dir_all(p)?;
        }
        let mut out = fs::File::create(out_path)?;
        std::io::copy(&mut entry, &mut out)?;
    }

    let _ = fs::remove_file(tmp_zip);
    Ok(inst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atlauncher_deserialize_null_description_and_safe_name() {
        let sample = r#"[
            {
                "id": 556,
                "name": "HarvestBlock",
                "type": "public",
                "description": null,
                "versions": [{"version": "1.0.0", "minecraft": "1.12.2"}]
            },
            {
                "id": 2,
                "name": "Magicality: The Next Dimension",
                "type": "public",
                "description": "Magic pack",
                "versions": [{"version": "ALPHA-2.0", "minecraft": "1.7.10"}]
            }
        ]"#;
        let packs: Vec<AtlPack> = serde_json::from_str(sample).unwrap();
        assert_eq!(packs.len(), 2);
        assert_eq!(packs[0].resolved_safe_name(), "HarvestBlock");
        assert_eq!(packs[0].description_text(), "");
        assert_eq!(
            packs[1].resolved_safe_name(),
            "MagicalityTheNextDimension"
        );
        assert_eq!(
            packs[1].icon_url(),
            "https://download.nodecdn.net/containers/atl/launcher/images/magicalitythenextdimension.png"
        );
    }

    #[tokio::test]
    async fn test_cf_unconfigured_error_is_user_friendly_and_safe() {
        let cfg = LauncherConfig::default();
        if cfg.is_curseforge_configured() {
            return;
        }
        let err = ensure_cf_configured(&cfg).unwrap_err();
        let msg = err.to_string();
        assert!(!msg.contains("local dev build"));
        assert!(!msg.contains("REDLAUNCH_CF_API_KEY"));
        assert!(msg.contains("Modrinth"));

        // Must fail before creating any instance directory
        let tmp = std::env::temp_dir().join(format!(
            "redlaunch_cf_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let paths = LauncherPaths::from_root(tmp.clone()).unwrap();
        let client = Client::new();
        let res = install_local_curseforge_modpack(
            &client,
            &cfg,
            &paths,
            &tmp.join("nonexistent.zip"),
            None,
            None,
            None,
        )
        .await;
        assert!(matches!(res, Err(LauncherError::Provider { .. })));
        let count = fs::read_dir(&paths.instances).unwrap().count();
        assert_eq!(count, 0);
        let _ = fs::remove_dir_all(tmp);
    }
}
