use crate::instances::{InstanceConfig, ModLoaderKind};
use crate::minecraft::download::{download_batch, download_file, DownloadTask};
use crate::minecraft::version::{maven_to_path, ArgumentsBlock, Library, VersionMeta};
use crate::{LauncherError, LauncherPaths, Result};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Deserialize)]
struct ForgeVersionJson {
    #[serde(rename = "mainClass")]
    main_class: String,
    #[serde(default)]
    libraries: Vec<Library>,
    arguments: Option<ArgumentsBlock>,
    #[serde(rename = "minecraftArguments")]
    minecraft_arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct InstallProfile {
    #[serde(default)]
    libraries: Vec<Library>,
    #[serde(default)]
    data: HashMap<String, DataEntry>,
    #[serde(default)]
    processors: Vec<ProcessorEntry>,
}

#[derive(Debug, Deserialize)]
struct DataEntry {
    client: String,
}

#[derive(Debug, Deserialize)]
struct ProcessorEntry {
    #[serde(default)]
    sides: Vec<String>,
    jar: String,
    #[serde(default)]
    classpath: Vec<String>,
    #[serde(default)]
    args: Vec<String>,
}

/// Downloads the official Forge or NeoForge installer JAR, extracts `version.json`,
/// runs any required client processors via Java (for modern 1.13+ Forge/NeoForge),
/// and merges the loader's mainClass, libraries, and arguments into `meta`.
pub async fn apply_forge_or_neoforge(
    client: &Client,
    paths: &LauncherPaths,
    instance: &InstanceConfig,
    loader_version: &str,
    java_bin: &Path,
    client_jar: &Path,
    meta: &mut VersionMeta,
    log_tx: &UnboundedSender<String>,
) -> Result<()> {
    let is_neoforge = instance.loader == ModLoaderKind::NeoForge;
    let installer_url = if is_neoforge {
        format!(
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/{loader_version}/neoforge-{loader_version}-installer.jar"
        )
    } else {
        let full_ver = if loader_version.starts_with(&format!("{}-", instance.mc_version)) {
            loader_version.to_string()
        } else {
            format!("{}-{loader_version}", instance.mc_version)
        };
        format!(
            "https://maven.minecraftforge.net/net/minecraftforge/forge/{full_ver}/forge-{full_ver}-installer.jar"
        )
    };

    let cache_dir = paths.meta.join(if is_neoforge { "neoforge" } else { "forge" });
    fs::create_dir_all(&cache_dir)?;
    let installer_jar = cache_dir.join(format!("{}-{loader_version}-installer.jar", instance.mc_version));
    let marker_file = cache_dir.join(format!("{}-{loader_version}.installed", instance.mc_version));

    let _ = log_tx.send(format!(
        "[Loader] Downloading {} {} installer...",
        instance.loader.display_name(),
        loader_version
    ));
    download_file(
        client,
        &DownloadTask {
            url: installer_url,
            dest: installer_jar.clone(),
            sha1: None,
            label: format!("{} installer", instance.loader.display_name()),
        },
    )
    .await?;

    let archive_file = fs::File::open(&installer_jar)?;
    let mut archive = zip::ZipArchive::new(archive_file)?;

    // Extract version.json
    let mut version_json_str = String::new();
    archive
        .by_name("version.json")
        .map_err(|_| {
            LauncherError::Loader(format!(
                "{} installer did not contain version.json (very old Forge versions <1.13 use legacy profile format)",
                instance.loader.display_name()
            ))
        })?
        .read_to_string(&mut version_json_str)?;
    let forge_ver: ForgeVersionJson = serde_json::from_str(&version_json_str)?;

    // Run install_profile.json processors once per MC+loader version
    if !marker_file.exists() {
        let mut profile_str = String::new();
        let has_profile = {
            if let Ok(mut prof_entry) = archive.by_name("install_profile.json") {
                prof_entry.read_to_string(&mut profile_str)?;
                true
            } else {
                false
            }
        };
        if has_profile {
            if let Ok(profile) = serde_json::from_str::<InstallProfile>(&profile_str) {
                run_processors(
                    client,
                    paths,
                    &mut archive,
                    &profile,
                    java_bin,
                    client_jar,
                    &cache_dir,
                    log_tx,
                )
                .await?;
            }
        }
        let _ = fs::write(&marker_file, "ok");
    }

    // Merge Forge/NeoForge version.json into Vanilla VersionMeta
    meta.main_class = forge_ver.main_class;
    meta.libraries.extend(forge_ver.libraries);
    if let Some(extra_args) = forge_ver.arguments {
        if let Some(base_args) = &mut meta.arguments {
            base_args.jvm.extend(extra_args.jvm);
            base_args.game.extend(extra_args.game);
        } else {
            meta.arguments = Some(extra_args);
        }
    } else if let Some(legacy) = forge_ver.minecraft_arguments {
        meta.minecraft_arguments = Some(legacy);
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_processors(
    client: &Client,
    paths: &LauncherPaths,
    archive: &mut zip::ZipArchive<fs::File>,
    profile: &InstallProfile,
    java_bin: &Path,
    client_jar: &Path,
    cache_dir: &Path,
    log_tx: &UnboundedSender<String>,
) -> Result<()> {
    // 1. Download all processor libraries
    let mut dl_tasks = Vec::new();
    for lib in &profile.libraries {
        if let Some(art) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
            if art.url.is_empty() {
                continue;
            }
            let rel = art
                .path
                .clone()
                .or_else(|| maven_to_path(&lib.name))
                .unwrap_or_default();
            if rel.is_empty() {
                continue;
            }
            dl_tasks.push(DownloadTask {
                url: art.url.clone(),
                dest: paths.libraries.join(&rel),
                sha1: art.sha1.clone(),
                label: lib.name.clone(),
            });
        }
    }
    if !dl_tasks.is_empty() {
        let _ = log_tx.send(format!(
            "[Loader] Downloading {} installer libraries...",
            dl_tasks.len()
        ));
        download_batch(client, dl_tasks, 10, "Loader Libs", None).await?;
    }

    // Extract bundled maven/ files from installer JAR into libraries/
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_string();
        if let Some(rel) = name.strip_prefix("maven/") {
            if rel.is_empty() || entry.is_dir() {
                continue;
            }
            let dest = paths.libraries.join(rel);
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p)?;
            }
            let mut out = fs::File::create(dest)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }

    // 2. Resolve install_profile `data` map
    let data_dir = cache_dir.join("data");
    fs::create_dir_all(&data_dir)?;
    let mut data_vars: HashMap<String, String> = HashMap::new();
    data_vars.insert("SIDE".to_string(), "client".to_string());
    data_vars.insert("MINECRAFT_JAR".to_string(), client_jar.to_string_lossy().to_string());
    data_vars.insert("ROOT".to_string(), paths.root.to_string_lossy().to_string());
    data_vars.insert("LIBRARY_DIR".to_string(), paths.libraries.to_string_lossy().to_string());

    for (key, entry) in &profile.data {
        let val = entry.client.as_str();
        let resolved = if val.starts_with('[') && val.ends_with(']') {
            let coord = &val[1..val.len() - 1];
            maven_to_path_ext(coord)
                .map(|rel| paths.libraries.join(rel).to_string_lossy().to_string())
                .unwrap_or_else(|| val.to_string())
        } else if val.starts_with('\'') && val.ends_with('\'') {
            val[1..val.len() - 1].to_string()
        } else if val.starts_with('/') {
            let trimmed = val.trim_start_matches('/');
            let out_file = data_dir.join(trimmed);
            if let Ok(mut zf) = archive.by_name(trimmed) {
                if let Some(p) = out_file.parent() {
                    fs::create_dir_all(p)?;
                }
                let mut out = fs::File::create(&out_file)?;
                std::io::copy(&mut zf, &mut out)?;
            }
            out_file.to_string_lossy().to_string()
        } else {
            val.to_string()
        };
        data_vars.insert(key.clone(), resolved);
    }

    // 3. Execute client processors sequentially
    let cp_sep = if cfg!(windows) { ";" } else { ":" };
    for (idx, proc_item) in profile.processors.iter().enumerate() {
        if !proc_item.sides.is_empty() && !proc_item.sides.iter().any(|s| s == "client") {
            continue;
        }
        let jar_rel = maven_to_path_ext(&proc_item.jar)
            .ok_or_else(|| LauncherError::Loader(format!("Invalid processor jar: {}", proc_item.jar)))?;
        let jar_path = paths.libraries.join(&jar_rel);
        let main_class = read_jar_main_class(&jar_path)?;

        let mut cp: Vec<PathBuf> = vec![jar_path];
        for c in &proc_item.classpath {
            if let Some(r) = maven_to_path_ext(c) {
                cp.push(paths.libraries.join(r));
            }
        }
        let cp_str = cp
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(cp_sep);

        let mut resolved_args = Vec::new();
        for a in &proc_item.args {
            if a.starts_with('[') && a.ends_with(']') {
                let coord = &a[1..a.len() - 1];
                if let Some(r) = maven_to_path_ext(coord) {
                    resolved_args.push(paths.libraries.join(r).to_string_lossy().to_string());
                    continue;
                }
            }
            let mut s = a.clone();
            for (k, v) in &data_vars {
                s = s.replace(&format!("{{{k}}}"), v);
            }
            resolved_args.push(s);
        }

        let _ = log_tx.send(format!(
            "[Loader] Running Forge/NeoForge processor {}/{} ({})...",
            idx + 1,
            profile.processors.len(),
            main_class
        ));
        let mut proc_cmd = Command::new(java_bin);
        proc_cmd
            .arg("-cp")
            .arg(&cp_str)
            .arg(&main_class)
            .args(&resolved_args);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            proc_cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = proc_cmd
            .output()
            .await
            .map_err(|e| LauncherError::Loader(format!("Processor spawn failed: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(LauncherError::Loader(format!(
                "Processor {main_class} failed ({}): {stderr}",
                output.status
            )));
        }
    }

    Ok(())
}

/// Extended Maven coord parser supporting `@ext` suffix (e.g. `net.minecraft:client:1.21.4:slim@jar` or `@lzma`).
fn maven_to_path_ext(coord: &str) -> Option<String> {
    let (base, ext) = match coord.split_once('@') {
        Some((b, e)) => (b, e),
        None => (coord, "jar"),
    };
    let parts: Vec<&str> = base.split(':').collect();
    if parts.len() < 3 {
        return None;
    }
    let group_path = parts[0].replace('.', "/");
    let artifact = parts[1];
    let version = parts[2];
    let file_name = if parts.len() >= 4 {
        format!("{artifact}-{version}-{}.{ext}", parts[3])
    } else {
        format!("{artifact}-{version}.{ext}")
    };
    Some(format!("{group_path}/{artifact}/{version}/{file_name}"))
}

fn read_jar_main_class(jar_path: &Path) -> Result<String> {
    let file = fs::File::open(jar_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut manifest = String::new();
    archive
        .by_name("META-INF/MANIFEST.MF")?
        .read_to_string(&mut manifest)?;
    for line in manifest.lines() {
        if let Some(mc) = line.strip_prefix("Main-Class:") {
            return Ok(mc.trim().to_string());
        }
    }
    Err(LauncherError::Loader(format!(
        "Main-Class not found in {}",
        jar_path.display()
    )))
}
