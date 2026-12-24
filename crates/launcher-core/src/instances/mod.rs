pub mod model;

pub use model::{ContentFolder, InstalledMod, InstanceConfig, ModLoaderKind};

use crate::{LauncherError, LauncherPaths, Result};
use chrono::Utc;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportArchiveKind {
    RedLaunchBackup,
    ModrinthMrpack,
    CurseForgeModpack,
}

impl ImportArchiveKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::RedLaunchBackup => "RedLaunch Backup (.zip)",
            Self::ModrinthMrpack => "Modrinth Modpack (.mrpack)",
            Self::CurseForgeModpack => "CurseForge Modpack (.zip)",
        }
    }
}

/// Detects whether a local `.zip` or `.mrpack` archive is a RedLaunch backup,
/// Modrinth `.mrpack`, or CurseForge modpack.
pub fn inspect_archive_kind(path: &Path) -> Result<ImportArchiveKind> {
    if !path.exists() {
        return Err(LauncherError::Other(format!(
            "File not found: {}",
            path.display()
        )));
    }
    let file = fs::File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    if archive.by_name("instance.toml").is_ok() {
        return Ok(ImportArchiveKind::RedLaunchBackup);
    }
    if archive.by_name("modrinth.index.json").is_ok() {
        return Ok(ImportArchiveKind::ModrinthMrpack);
    }
    if archive.by_name("manifest.json").is_ok() {
        return Ok(ImportArchiveKind::CurseForgeModpack);
    }
    Err(LauncherError::Other(
        "Unsupported archive format. Expected a RedLaunch backup (.zip with instance.toml), Modrinth (.mrpack), or CurseForge modpack (.zip with manifest.json).".into(),
    ))
}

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

    pub fn create_unique(
        &self,
        name: String,
        group: String,
        mc_version: String,
        loader: ModLoaderKind,
        loader_version: Option<String>,
    ) -> Result<InstanceConfig> {
        let trimmed = name.trim();
        let base_label = if trimmed.is_empty() {
            "Imported Instance".to_string()
        } else {
            trimmed.to_string()
        };
        let mut candidate_name = base_label.clone();
        let mut candidate_id = sanitize_id(&candidate_name);
        let mut n = 2u32;
        while candidate_id.is_empty() || self.paths.instance_dir(&candidate_id).exists() {
            candidate_name = format!("{base_label} ({n})");
            candidate_id = sanitize_id(&candidate_name);
            n += 1;
        }
        self.create(candidate_name, group, mc_version, loader, loader_version)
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

    /// Exports an instance (metadata + `.minecraft` excluding logs/crash-reports) into a shareable `.zip`.
    pub fn export_zip(&self, id: &str, dest_zip: &Path) -> Result<PathBuf> {
        let inst_dir = self.paths.instance_dir(id);
        if !inst_dir.exists() {
            return Err(LauncherError::InstanceNotFound(id.to_string()));
        }
        if let Some(parent) = dest_zip.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = fs::File::create(dest_zip)?;
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zip_dir_recursive(&inst_dir, &inst_dir, &mut zip, opts)?;
        zip.finish()?;
        Ok(dest_zip.to_path_buf())
    }

    /// Imports a previously exported RedLaunch `.zip` instance archive.
    pub fn import_zip(&self, zip_path: &Path) -> Result<InstanceConfig> {
        self.import_zip_with_name(zip_path, None)
    }

    /// Imports a previously exported RedLaunch `.zip` instance archive, with an optional custom name.
    pub fn import_zip_with_name(
        &self,
        zip_path: &Path,
        custom_name: Option<&str>,
    ) -> Result<InstanceConfig> {
        let file = fs::File::open(zip_path)?;
        let mut archive = zip::ZipArchive::new(file)?;
        let mut toml_raw = String::new();
        archive
            .by_name("instance.toml")
            .map_err(|_| LauncherError::Other("Archive does not contain instance.toml".into()))?
            .read_to_string(&mut toml_raw)?;
        let mut cfg: InstanceConfig = toml::from_str(&toml_raw)?;

        let desired_name = custom_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| cfg.name.clone());

        // Avoid overwriting an existing instance
        let mut base_name = desired_name.clone();
        let mut candidate_id = sanitize_id(&base_name);
        let mut n = 2u32;
        while candidate_id.is_empty() || self.paths.instance_dir(&candidate_id).exists() {
            base_name = format!("{desired_name} ({n})");
            candidate_id = sanitize_id(&base_name);
            n += 1;
        }
        cfg.id = candidate_id.clone();
        cfg.name = base_name;

        let dest_root = self.paths.instance_dir(&cfg.id);
        fs::create_dir_all(&dest_root)?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            let out = dest_root.join(&rel);
            if entry.is_dir() {
                fs::create_dir_all(&out)?;
            } else {
                if let Some(p) = out.parent() {
                    fs::create_dir_all(p)?;
                }
                let mut f = fs::File::create(&out)?;
                std::io::copy(&mut entry, &mut f)?;
            }
        }
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Lists `.zip` and `.mrpack` archives saved in RedLaunch's `exports/` directory (newest first).
    pub fn list_exported_archives(&self) -> Vec<PathBuf> {
        let dir = self.paths.root().join("exports");
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if !p.is_file() {
                    return None;
                }
                let ext = p.extension()?.to_string_lossy().to_ascii_lowercase();
                if ext != "zip" && ext != "mrpack" {
                    return None;
                }
                let mtime = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                Some((mtime, p))
            })
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0));
        files.into_iter().map(|(_, p)| p).collect()
    }
}

fn zip_dir_recursive<W: Write + std::io::Seek>(
    base: &Path,
    cur: &Path,
    zip: &mut zip::ZipWriter<W>,
    opts: SimpleFileOptions,
) -> Result<()> {
    for entry in fs::read_dir(cur)? {
        let entry = entry?;
        let path = entry.path();
        let rel = path.strip_prefix(base).unwrap_or(&path);
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if rel_str.starts_with(".minecraft/logs") || rel_str.starts_with(".minecraft/crash-reports") {
            continue;
        }
        if path.is_dir() {
            zip_dir_recursive(base, &path, zip, opts)?;
        } else if path.is_file() {
            zip.start_file(rel_str, opts)?;
            let mut f = fs::File::open(&path)?;
            std::io::copy(&mut f, zip)?;
        }
    }
    Ok(())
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

    #[test]
    fn test_export_and_import_zip_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("redlaunch_test_{}", uuid::Uuid::new_v4().simple()));
        let paths = LauncherPaths::from_root(tmp.clone()).unwrap();
        let mgr = InstanceManager::new(paths.clone());
        let inst = mgr
            .create("TestPack".into(), "Default".into(), "1.21.4".into(), ModLoaderKind::Vanilla, None)
            .unwrap();
        fs::write(paths.instance_minecraft_dir(&inst.id).join("options.txt"), "fov:0.5\n").unwrap();

        let archive = tmp.join("export.zip");
        mgr.export_zip(&inst.id, &archive).unwrap();
        assert!(archive.exists());
        assert_eq!(inspect_archive_kind(&archive).unwrap(), ImportArchiveKind::RedLaunchBackup);

        let imported = mgr.import_zip_with_name(&archive, Some("Restored Pack")).unwrap();
        assert_ne!(imported.id, inst.id);
        assert_eq!(imported.name, "Restored Pack");
        assert_eq!(imported.mc_version, "1.21.4");
        assert!(paths.instance_minecraft_dir(&imported.id).join("options.txt").exists());
        let _ = fs::remove_dir_all(tmp);
    }
}
