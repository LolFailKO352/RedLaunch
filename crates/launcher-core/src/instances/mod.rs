pub mod model;

pub use model::{InstalledMod, InstanceConfig, ModLoaderKind};

use crate::{LauncherError, LauncherPaths, Result};
use chrono::Utc;
use std::fs;
use std::path::Path;

pub struct InstanceManager {
    paths: LauncherPaths,
}

impl InstanceManager {
    pub fn new(paths: LauncherPaths) -> Self {
        Self { paths }
    }

    pub fn list(&self) -> Result<Vec<InstanceConfig>> {
        let mut instances = Vec::new();
        if !self.paths.instances.exists() {
            return Ok(instances);
        }
        for entry in fs::read_dir(&self.paths.instances)? {
            let entry = entry?;
            if !entry.path().is_dir() {
                continue;
            }
            let cfg_path = entry.path().join("instance.toml");
            if cfg_path.exists() {
                let raw = fs::read_to_string(&cfg_path)?;
                if let Ok(cfg) = toml::from_str::<InstanceConfig>(&raw) {
                    instances.push(cfg);
                }
            }
        }
        instances.sort_by(|a, b| {
            a.group
                .cmp(&b.group)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(instances)
    }

    pub fn load(&self, id: &str) -> Result<InstanceConfig> {
        let cfg_path = self.paths.instance_dir(id).join("instance.toml");
        if !cfg_path.exists() {
            return Err(LauncherError::InstanceNotFound(id.to_string()));
        }
        let raw = fs::read_to_string(&cfg_path)?;
        Ok(toml::from_str(&raw)?)
    }

    pub fn save(&self, cfg: &InstanceConfig) -> Result<()> {
        let dir = self.paths.instance_dir(&cfg.id);
        fs::create_dir_all(&dir)?;
        fs::create_dir_all(self.paths.instance_minecraft_dir(&cfg.id))?;
        let raw = toml::to_string_pretty(cfg)?;
        fs::write(dir.join("instance.toml"), raw)?;
        Ok(())
    }

    pub fn create(
        &self,
        name: String,
        group: String,
        mc_version: String,
        loader: ModLoaderKind,
        loader_version: Option<String>,
    ) -> Result<InstanceConfig> {
        let id = sanitize_id(&name);
        if id.is_empty() {
            return Err(LauncherError::Other("Instance name cannot be empty".into()));
        }
        let dir = self.paths.instance_dir(&id);
        if dir.exists() {
            return Err(LauncherError::InstanceAlreadyExists(name));
        }

        let cfg = InstanceConfig {
            id: id.clone(),
            name,
            group: if group.trim().is_empty() {
                "Default".to_string()
            } else {
                group.trim().to_string()
            },
            mc_version,
            loader,
            loader_version,
            java_path: None,
            min_memory_mb: None,
            max_memory_mb: None,
            jvm_args: None,
            created_at: Utc::now(),
            last_played: None,
            total_playtime_secs: 0,
            source_provider: None,
            source_project_id: None,
        };

        self.save(&cfg)?;
        fs::create_dir_all(self.paths.instance_minecraft_dir(&id).join("mods"))?;
        Ok(cfg)
    }

    pub fn duplicate(&self, id: &str, new_name: String) -> Result<InstanceConfig> {
        let src_cfg = self.load(id)?;
        let new_id = sanitize_id(&new_name);
        let dst_dir = self.paths.instance_dir(&new_id);
        if dst_dir.exists() {
            return Err(LauncherError::InstanceAlreadyExists(new_name));
        }
        copy_dir_recursive(&self.paths.instance_dir(id), &dst_dir)?;
        let mut new_cfg = src_cfg;
        new_cfg.id = new_id;
        new_cfg.name = new_name;
        new_cfg.created_at = Utc::now();
        new_cfg.last_played = None;
        new_cfg.total_playtime_secs = 0;
        self.save(&new_cfg)?;
        Ok(new_cfg)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let dir = self.paths.instance_dir(id);
        if !dir.exists() {
            return Err(LauncherError::InstanceNotFound(id.to_string()));
        }
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    pub fn list_mods(&self, id: &str) -> Result<Vec<InstalledMod>> {
        let mods_dir = self.paths.instance_minecraft_dir(id).join("mods");
        if !mods_dir.exists() {
            return Ok(Vec::new());
        }
        let mut mods = Vec::new();
        for entry in fs::read_dir(&mods_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().to_string();
            let enabled = if file_name.ends_with(".jar") {
                true
            } else if file_name.ends_with(".jar.disabled") {
                false
            } else {
                continue;
            };
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            mods.push(InstalledMod {
                file_name,
                path,
                enabled,
                size_bytes,
            });
        }
        mods.sort_by(|a, b| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()));
        Ok(mods)
    }

    pub fn toggle_mod(&self, id: &str, file_name: &str) -> Result<bool> {
        let mods_dir = self.paths.instance_minecraft_dir(id).join("mods");
        let src = mods_dir.join(file_name);
        if !src.exists() {
            return Err(LauncherError::Other(format!("Mod not found: {file_name}")));
        }
        let (dst_name, now_enabled) = if let Some(stripped) = file_name.strip_suffix(".disabled") {
            (stripped.to_string(), true)
        } else {
            (format!("{file_name}.disabled"), false)
        };
        fs::rename(src, mods_dir.join(dst_name))?;
        Ok(now_enabled)
    }

    pub fn delete_mod(&self, id: &str, file_name: &str) -> Result<()> {
        let path = self.paths.instance_minecraft_dir(id).join("mods").join(file_name);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

pub fn sanitize_id(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_id() {
        assert_eq!(sanitize_id("My Fabric 1.21.4!"), "my_fabric_1214");
        assert_eq!(sanitize_id("  RLCraft_2  "), "rlcraft_2");
    }
}
