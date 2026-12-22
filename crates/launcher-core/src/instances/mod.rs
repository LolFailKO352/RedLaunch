pub mod model;

pub use model::{ContentFolder, InstalledMod, InstanceConfig, ModLoaderKind};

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
        let mc_dir = self.paths.instance_minecraft_dir(&id);
        fs::create_dir_all(mc_dir.join("mods"))?;
        fs::create_dir_all(mc_dir.join("resourcepacks"))?;
        fs::create_dir_all(mc_dir.join("shaderpacks"))?;
        fs::create_dir_all(mc_dir.join("saves"))?;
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

    pub fn content_dir(&self, id: &str, folder: ContentFolder) -> std::path::PathBuf {
        self.paths
            .instance_minecraft_dir(id)
            .join(folder.subdir_name())
    }

    pub fn list_content(&self, id: &str, folder: ContentFolder) -> Result<Vec<InstalledMod>> {
        let dir = self.content_dir(id, folder);
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut items = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().to_string();
            let is_dir = path.is_dir();

            let enabled = match folder {
                ContentFolder::Mods => {
                    if is_dir {
                        continue;
                    }
                    if file_name.ends_with(".jar") {
                        true
                    } else if file_name.ends_with(".jar.disabled") {
                        false
                    } else {
                        continue;
                    }
                }
                ContentFolder::ResourcePacks | ContentFolder::ShaderPacks => {
                    if file_name.ends_with(".disabled") {
                        false
                    } else if is_dir || file_name.ends_with(".zip") {
                        true
                    } else {
                        continue;
                    }
                }
                ContentFolder::Worlds => {
                    if !is_dir {
                        continue;
                    }
                    true
                }
            };

            let size_bytes = if is_dir {
                dir_size_shallow(&path)
            } else {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            };
            items.push(InstalledMod {
                file_name,
                path,
                enabled,
                is_dir,
                size_bytes,
            });
        }
        items.sort_by(|a, b| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()));
        Ok(items)
    }

    pub fn toggle_content(&self, id: &str, folder: ContentFolder, file_name: &str) -> Result<bool> {
        if folder == ContentFolder::Worlds {
            return Ok(true);
        }
        let dir = self.content_dir(id, folder);
        let src = dir.join(file_name);
        if !src.exists() {
            return Err(LauncherError::Other(format!("Item not found: {file_name}")));
        }
        let (dst_name, now_enabled) = if let Some(stripped) = file_name.strip_suffix(".disabled") {
            (stripped.to_string(), true)
        } else {
            (format!("{file_name}.disabled"), false)
        };
        fs::rename(src, dir.join(dst_name))?;
        Ok(now_enabled)
    }

    pub fn delete_content(&self, id: &str, folder: ContentFolder, file_name: &str) -> Result<()> {
        let path = self.content_dir(id, folder).join(file_name);
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn list_mods(&self, id: &str) -> Result<Vec<InstalledMod>> {
        self.list_content(id, ContentFolder::Mods)
    }

    pub fn toggle_mod(&self, id: &str, file_name: &str) -> Result<bool> {
        self.toggle_content(id, ContentFolder::Mods, file_name)
    }

    pub fn delete_mod(&self, id: &str, file_name: &str) -> Result<()> {
        self.delete_content(id, ContentFolder::Mods, file_name)
    }
}

fn dir_size_shallow(dir: &Path) -> u64 {
    let mut sum = 0u64;
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    sum = sum.saturating_add(m.len());
                }
            }
        }
    }
    sum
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
