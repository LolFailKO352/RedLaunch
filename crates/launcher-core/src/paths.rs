use crate::Result;
use directories::ProjectDirs;
use std::fs;
use std::path::{Path, PathBuf};

/// Manages all launcher directories across Windows, Linux, and macOS.
/// Supports portable mode if a `portable.txt` marker exists beside the executable.
#[derive(Debug, Clone)]
pub struct LauncherPaths {
    pub root: PathBuf,
    pub instances: PathBuf,
    pub meta: PathBuf,
    pub assets: PathBuf,
    pub libraries: PathBuf,
    pub versions: PathBuf,
    pub runtimes: PathBuf,
    pub updates: PathBuf,
    pub icons_cache: PathBuf,
    pub accounts_file: PathBuf,
    pub config_file: PathBuf,
}

impl LauncherPaths {
    pub fn detect() -> Result<Self> {
        let root = if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("portable.txt").exists() {
                    dir.join("data")
                } else {
                    Self::default_data_dir()
                }
            } else {
                Self::default_data_dir()
            }
        } else {
            Self::default_data_dir()
        };

        Self::from_root(root)
    }

    fn default_data_dir() -> PathBuf {
        if let Some(proj) = ProjectDirs::from("dev", "redlaunch", "RedLaunch") {
            proj.data_local_dir().to_path_buf()
        } else {
            PathBuf::from(".redlaunch")
        }
    }

    pub fn from_root(root: PathBuf) -> Result<Self> {
        let paths = Self {
            instances: root.join("instances"),
            meta: root.join("meta"),
            assets: root.join("assets"),
            libraries: root.join("libraries"),
            versions: root.join("versions"),
            runtimes: root.join("runtimes"),
            updates: root.join("updates"),
            icons_cache: root.join("meta").join("icons"),
            accounts_file: root.join("accounts.json"),
            config_file: root.join("config.toml"),
            root,
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.root,
            &self.instances,
            &self.meta,
            &self.assets,
            &self.libraries,
            &self.versions,
            &self.runtimes,
            &self.updates,
            &self.icons_cache,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn instance_dir(&self, id: &str) -> PathBuf {
        self.instances.join(id)
    }

    pub fn instance_minecraft_dir(&self, id: &str) -> PathBuf {
        self.instance_dir(id).join(".minecraft")
    }

    pub fn instance_natives_dir(&self, id: &str) -> PathBuf {
        self.instance_dir(id).join("natives")
    }

    pub fn assets_indexes_dir(&self) -> PathBuf {
        self.assets.join("indexes")
    }

    pub fn assets_objects_dir(&self) -> PathBuf {
        self.assets.join("objects")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}
