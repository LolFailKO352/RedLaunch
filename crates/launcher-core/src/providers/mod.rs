pub mod modrinth;
pub mod other;

use crate::config::LauncherConfig;
use crate::instances::ModLoaderKind;
use crate::Result;
use reqwest::Client;
use serde::{Deserialize, Serialize};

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
    match q.provider {
        ProviderKind::Modrinth => modrinth::search(client, q).await,
        ProviderKind::CurseForge => other::search_curseforge(client, &cfg.curseforge_api_key, q).await,
        ProviderKind::Ftb => other::search_ftb(client, q).await,
        ProviderKind::AtLauncher => other::search_atlauncher(client, q).await,
        ProviderKind::Technic => other::search_technic(client, q).await,
    }
}
