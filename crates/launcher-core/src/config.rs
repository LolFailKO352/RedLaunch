use crate::{LauncherPaths, Result};
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub default_min_memory_mb: u32,
    pub default_max_memory_mb: u32,
    pub default_java_path: Option<String>,
    pub default_jvm_args: String,
    pub max_concurrent_downloads: usize,
    pub close_launcher_on_game_start: bool,
    pub show_console_on_launch: bool,
    /// Optional custom Microsoft Entra / Azure App Client ID for Device Code OAuth.
    /// Leave empty to configure later in Settings (see README).
    pub microsoft_client_id: String,
    /// Optional CurseForge Core API key for searching/downloading CurseForge mods & packs.
    pub curseforge_api_key: String,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            default_min_memory_mb: 1024,
            default_max_memory_mb: 4096,
            default_java_path: None,
            default_jvm_args: "-XX:+UseG1GC -XX:+UnlockExperimentalVMOptions".to_string(),
            max_concurrent_downloads: 12,
            close_launcher_on_game_start: false,
            show_console_on_launch: true,
            microsoft_client_id: String::new(),
            curseforge_api_key: String::new(),
        }
    }
}

impl LauncherConfig {
    pub fn load(paths: &LauncherPaths) -> Result<Self> {
        if !paths.config_file.exists() {
            let cfg = Self::default();
            cfg.save(paths)?;
            return Ok(cfg);
        }
        let raw = fs::read_to_string(&paths.config_file)?;
        Ok(toml::from_str(&raw)?)
    }

    pub fn save(&self, paths: &LauncherPaths) -> Result<()> {
        let raw = toml::to_string_pretty(self)?;
        fs::write(&paths.config_file, raw)?;
        Ok(())
    }
}
