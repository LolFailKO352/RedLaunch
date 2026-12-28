use crate::{LauncherPaths, Result};
use serde::{Deserialize, Serialize};
use std::fs;

/// Compile-time secrets injected during CI release builds (GitHub Actions Secrets).
/// Regular end users never need to configure API keys or OAuth Client IDs.
pub const BUILTIN_MS_CLIENT_ID: Option<&str> = option_env!("REDLAUNCH_MS_CLIENT_ID");
pub const BUILTIN_CF_API_KEY: Option<&str> = option_env!("REDLAUNCH_CF_API_KEY");
pub const BUILTIN_CF_PROXY_URL: Option<&str> = option_env!("REDLAUNCH_CF_PROXY_URL");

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
    /// Visual theme identifier ("crimson", "oled", "emerald", "nord", "catppuccin", "amber", "daylight").
    pub theme_id: String,
    /// Accent color override ("theme", "crimson", "emerald", "ocean", "violet", "amber", "rose", "cyan").
    pub accent_id: String,
    /// Denser instance cards for large modpack libraries.
    pub compact_cards: bool,
    /// Sidebar behavior ("auto", "expanded", "compact").
    pub sidebar_mode: String,
    /// UI corner roundness ("sharp", "rounded", "soft").
    pub corner_style: String,
    /// Show friendly personalized welcome banner on Instances home screen.
    pub show_welcome_banner: bool,
    /// Automatically check GitHub Releases for RedLaunch updates on startup.
    pub auto_check_updates: bool,
    /// Optional advanced override for Microsoft Entra / Azure App Client ID.
    pub microsoft_client_id: String,
    /// Optional advanced override for CurseForge Core API key.
    pub curseforge_api_key: String,
    /// Optional CurseForge proxy base URL (e.g. Cloudflare Worker holding the API key server-side).
    pub curseforge_proxy_url: String,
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
            show_console_on_launch: false,
            theme_id: "crimson".to_string(),
            accent_id: "theme".to_string(),
            compact_cards: false,
            sidebar_mode: "auto".to_string(),
            corner_style: "rounded".to_string(),
            show_welcome_banner: true,
            auto_check_updates: true,
            microsoft_client_id: String::new(),
            curseforge_api_key: String::new(),
            curseforge_proxy_url: String::new(),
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

    /// Returns the effective Microsoft OAuth Client ID (user override > compile-time baked secret).
    pub fn effective_ms_client_id(&self) -> Option<String> {
        if !self.microsoft_client_id.trim().is_empty() {
            return Some(self.microsoft_client_id.trim().to_string());
        }
        BUILTIN_MS_CLIENT_ID
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    /// Returns the effective CurseForge API key (user override > compile-time baked secret).
    pub fn effective_cf_api_key(&self) -> Option<String> {
        if !self.curseforge_api_key.trim().is_empty() {
            return Some(self.curseforge_api_key.trim().to_string());
        }
        BUILTIN_CF_API_KEY
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    /// Returns the effective CurseForge proxy URL if configured (allows keyless client access).
    pub fn effective_cf_proxy_url(&self) -> Option<String> {
        if !self.curseforge_proxy_url.trim().is_empty() {
            return Some(self.curseforge_proxy_url.trim().trim_end_matches('/').to_string());
        }
        BUILTIN_CF_PROXY_URL
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_end_matches('/').to_string())
    }

    /// Returns true if either a CurseForge proxy URL or an API key is available.
    pub fn is_curseforge_configured(&self) -> bool {
        self.effective_cf_proxy_url().is_some() || self.effective_cf_api_key().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_curseforge_configured_helper() {
        let mut cfg = LauncherConfig::default();
        cfg.curseforge_api_key = "test-key".to_string();
        assert!(cfg.is_curseforge_configured());

        cfg.curseforge_api_key.clear();
        cfg.curseforge_proxy_url = "https://example.workers.dev/".to_string();
        assert!(cfg.is_curseforge_configured());
        assert_eq!(
            cfg.effective_cf_proxy_url().as_deref(),
            Some("https://example.workers.dev")
        );
    }
}
