pub mod modrinth;
pub mod other;

use crate::config::LauncherConfig;
use crate::instances::{InstanceConfig, ModLoaderKind};
use crate::minecraft::download::ProgressEvent;
use crate::{LauncherPaths, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderKind {
    Modrinth,
    CurseForge,
    Ftb,
    AtLauncher,
    Technic,
}

impl ProviderKind {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Modrinth => "Modrinth",
            Self::CurseForge => "CurseForge",
            Self::Ftb => "FTB",
            Self::AtLauncher => "ATLauncher",
            Self::Technic => "Technic",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label.trim().to_ascii_lowercase().as_str() {
            "curseforge" => Self::CurseForge,
            "ftb" => Self::Ftb,
            "atlauncher" => Self::AtLauncher,
            "technic" => Self::Technic,
            _ => Self::Modrinth,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentKind {
    Mod,
    Modpack,
    ResourcePack,
    ShaderPack,
}

impl ContentKind {
    pub fn from_label(label: &str) -> Self {
        match label.trim().to_ascii_lowercase().as_str() {
            "mods" | "mod" => Self::Mod,
            "resource packs" | "resourcepacks" | "resourcepack" => Self::ResourcePack,
            "shader packs" | "shaderpacks" | "shaders" | "shader" => Self::ShaderPack,
            _ => Self::Modpack,
        }
    }

    pub fn target_subdir(&self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::ResourcePack => "resourcepacks",
            Self::ShaderPack => "shaderpacks",
            Self::Modpack => "",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Mod => "Mod",
            Self::Modpack => "Modpack",
            Self::ResourcePack => "Resource Pack",
            Self::ShaderPack => "Shader Pack",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItem {
    pub provider: ProviderKind,
    pub id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub downloads: u64,
    pub icon_url: Option<String>,
    pub kind: ContentKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GalleryImage {
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDetails {
    pub provider: ProviderKind,
    pub id: String,
    pub title: String,
    pub author: String,
    pub summary: String,
    pub body: String,
    pub downloads: u64,
    pub community_metric_label: String, // e.g. "12.4K followers", "4,512 thumbs up", "4.8/5 rating"
    pub categories: Vec<String>,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub webpage_url: String,
    pub discord_url: Option<String>,
    pub source_url: Option<String>,
    pub icon_url: Option<String>,
    pub gallery: Vec<GalleryImage>,
    pub is_modpack: bool,
}

#[derive(Debug, Clone)]
pub struct BlockedMod {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct ModpackInstallResult {
    pub instance: InstanceConfig,
    pub blocked_mods: Vec<BlockedMod>,
}

#[derive(Debug, Clone)]
pub struct SearchQuery {
    pub query: String,
    pub provider: ProviderKind,
    pub kind: ContentKind,
    pub mc_version: Option<String>,
    pub loader: Option<ModLoaderKind>,
    pub limit: usize,
}

pub async fn search_catalog(
    client: &Client,
    cfg: &LauncherConfig,
    q: &SearchQuery,
) -> Result<Vec<CatalogItem>> {
    if matches!(
        q.provider,
        ProviderKind::Ftb | ProviderKind::AtLauncher | ProviderKind::Technic
    ) && q.kind != ContentKind::Modpack
    {
        return Err(crate::LauncherError::Provider {
            provider: q.provider.display_name().into(),
            message: format!(
                "{} only hosts Modpacks. Use Modrinth or CurseForge to search for {}s.",
                q.provider.display_name(),
                q.kind.label()
            ),
        });
    }
    match q.provider {
        ProviderKind::Modrinth => modrinth::search(client, q).await,
        ProviderKind::CurseForge => other::search_curseforge(client, cfg, q).await,
        ProviderKind::Ftb => other::search_ftb(client, q).await,
        ProviderKind::AtLauncher => other::search_atlauncher(client, q).await,
        ProviderKind::Technic => other::search_technic(client, q).await,
    }
}

pub async fn fetch_project_details(
    client: &Client,
    cfg: &LauncherConfig,
    provider: ProviderKind,
    project_id: &str,
    is_modpack: bool,
) -> Result<ProjectDetails> {
    match provider {
        ProviderKind::Modrinth => modrinth::fetch_details(client, project_id, is_modpack).await,
        ProviderKind::CurseForge => other::fetch_curseforge_details(client, cfg, project_id, is_modpack).await,
        ProviderKind::Ftb => other::fetch_ftb_details(client, project_id).await,
        ProviderKind::AtLauncher => other::fetch_atlauncher_details(client, project_id).await,
        ProviderKind::Technic => other::fetch_technic_details(client, project_id).await,
    }
}

pub async fn install_content_from_provider(
    client: &Client,
    cfg: &LauncherConfig,
    paths: &LauncherPaths,
    provider: ProviderKind,
    instance: &InstanceConfig,
    project_id: &str,
    kind: ContentKind,
) -> Result<String> {
    match provider {
        ProviderKind::Modrinth => {
            modrinth::install_content(client, paths, instance, project_id, kind).await
        }
        ProviderKind::CurseForge => {
            other::install_curseforge_content(client, cfg, paths, instance, project_id, kind).await
        }
        _ => Err(crate::LauncherError::Provider {
            provider: provider.display_name().into(),
            message: "Individual mods, resource packs, and shaders are installed via Modrinth or CurseForge.".into(),
        }),
    }
}

pub async fn install_modpack_from_provider(
    client: &Client,
    cfg: &LauncherConfig,
    paths: &LauncherPaths,
    provider: ProviderKind,
    project_id: &str,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
) -> Result<ModpackInstallResult> {
    match provider {
        ProviderKind::Modrinth => {
            let inst = modrinth::install_modpack(
                client,
                paths,
                project_id,
                None,
                cfg.max_concurrent_downloads,
                progress_tx,
            )
            .await?;
            Ok(ModpackInstallResult {
                instance: inst,
                blocked_mods: Vec::new(),
            })
        }
        ProviderKind::CurseForge => {
            other::install_curseforge_modpack(client, cfg, paths, project_id, progress_tx).await
        }
        ProviderKind::Ftb => {
            let inst = other::install_ftb_modpack(
                client,
                paths,
                project_id,
                cfg.max_concurrent_downloads,
                progress_tx,
            )
            .await?;
            Ok(ModpackInstallResult {
                instance: inst,
                blocked_mods: Vec::new(),
            })
        }
        ProviderKind::AtLauncher => {
            let inst = other::install_atlauncher_modpack(
                client,
                paths,
                project_id,
                cfg.max_concurrent_downloads,
                progress_tx,
            )
            .await?;
            Ok(ModpackInstallResult {
                instance: inst,
                blocked_mods: Vec::new(),
            })
        }
        ProviderKind::Technic => {
            let inst = other::install_technic_modpack(client, paths, project_id, progress_tx).await?;
            Ok(ModpackInstallResult {
                instance: inst,
                blocked_mods: Vec::new(),
            })
        }
    }
}
