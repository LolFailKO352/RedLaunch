use crate::minecraft::download::{download_batch, DownloadTask, ProgressEvent};
use crate::{LauncherError, LauncherPaths, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tokio::sync::mpsc::UnboundedSender;

pub const MOJANG_JAVA_MANIFEST_URL: &str =
    "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JavaInstallation {
    pub path: PathBuf,
    pub version: String,
    pub major_version: u32,
    pub vendor: String,
    pub is_64bit: bool,
}

impl JavaInstallation {
    pub fn display_label(&self) -> String {
        format!(
            "Java {} ({}) - {}",
            self.major_version,
            self.version,
            self.path.display()
        )
    }
}

/// Recommended minimum Java major version for a given Minecraft version string.
pub fn recommended_java_major(mc_version: &str) -> u32 {
    let lower = mc_version.trim().to_ascii_lowercase();
    if lower.starts_with('a')
        || lower.starts_with('b')
        || lower.starts_with('c')
        || lower.starts_with("inf")
        || lower.starts_with("rd-")
    {
        return 8;
    }

    let parts: Vec<u32> = mc_version
        .split(['.', '-', '_'])
        .take(3)
        .filter_map(|p| p.parse::<u32>().ok())
        .collect();

    if parts.len() >= 2 && parts[0] == 1 {
        let minor = parts[1];
        let patch = parts.get(2).copied().unwrap_or(0);
        if minor > 20 || (minor == 20 && patch >= 5) {
            return 21;
        } else if minor >= 18 {
            return 17;
        } else if minor == 17 {
            return 16;
        } else {
            return 8;
        }
    }
    // Snapshots or modern 26.x+ releases default to Java 21
    21
}

/// Scans standard OS paths (Windows, Linux, macOS) + PATH/JAVA_HOME for installed Java runtimes.
pub fn detect_java_installations() -> Vec<JavaInstallation> {
    let mut candidates = Vec::new();
    let exe_name = if cfg!(windows) { "java.exe" } else { "java" };

    // 1. JAVA_HOME
    if let Ok(java_home) = std::env::var("JAVA_HOME") {
        candidates.push(PathBuf::from(java_home).join("bin").join(exe_name));
    }

    // 2. PATH
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let p = dir.join(exe_name);
            if p.exists() {
                candidates.push(p);
            }
        }
    }

    // 3. OS-specific standard directories
    let mut scan_roots: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        for base in [
            r"C:\Program Files\Java",
            r"C:\Program Files\Eclipse Adoptium",
            r"C:\Program Files\AdoptOpenJDK",
            r"C:\Program Files\Zulu",
            r"C:\Program Files\Microsoft",
            r"C:\Program Files\BellSoft",
            r"C:\Program Files (x86)\Java",
        ] {
            scan_roots.push(PathBuf::from(base));
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            scan_roots.push(PathBuf::from(&appdata).join("PrismLauncher").join("java"));
            scan_roots.push(PathBuf::from(&appdata).join("ATLauncher").join("runtimes").join("minecraft"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            scan_roots.push(PathBuf::from(&local).join("Packages"));
            scan_roots.push(PathBuf::from(&local).join("Programs").join("Eclipse Adoptium"));
        }
    }

    #[cfg(target_os = "linux")]
    {
        for base in [
            "/usr/lib/jvm",
            "/usr/lib64/jvm",
            "/usr/java",
            "/opt/java",
            "/opt/jdk",
        ] {
            scan_roots.push(PathBuf::from(base));
        }
        if let Ok(home) = std::env::var("HOME") {
            scan_roots.push(PathBuf::from(&home).join(".sdkman/candidates/java"));
            scan_roots.push(PathBuf::from(&home).join(".local/share/PrismLauncher/java"));
            scan_roots.push(PathBuf::from(&home).join(".jdks"));
        }
    }

    #[cfg(target_os = "macos")]
    {
        scan_roots.push(PathBuf::from("/Library/Java/JavaVirtualMachines"));
        scan_roots.push(PathBuf::from("/opt/homebrew/opt"));
        if let Ok(home) = std::env::var("HOME") {
            scan_roots.push(PathBuf::from(&home).join("Library/Java/JavaVirtualMachines"));
            scan_roots.push(PathBuf::from(&home).join("Library/Application Support/PrismLauncher/java"));
        }
    }

    for root in scan_roots {
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                let direct = p.join("bin").join(exe_name);
                if direct.exists() {
                    candidates.push(direct);
                }
                // macOS bundle layout: <jdk>/Contents/Home/bin/java
                let mac_home = p.join("Contents").join("Home").join("bin").join(exe_name);
                if mac_home.exists() {
                    candidates.push(mac_home);
                }
            }
        }
    }

    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for cand in candidates {
        let canonical = cand.canonicalize().unwrap_or(cand);
        if !canonical.exists() || !seen.insert(canonical.clone()) {
            continue;
        }
        if let Ok(info) = probe_java(&canonical) {
            found.push(info);
        }
    }

    found.sort_by(|a, b| b.major_version.cmp(&a.major_version).then(a.path.cmp(&b.path)));
    found
}

/// Executes `java -version` and parses version, major number, vendor, and architecture.
pub fn probe_java(path: &Path) -> Result<JavaInstallation> {
    let mut cmd = Command::new(path);
    cmd.arg("-version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd
        .output()
        .map_err(|e| LauncherError::Java(format!("Failed to execute {}: {e}", path.display())))?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stderr}\n{stdout}");

    let version = extract_quoted_version(&combined)
        .ok_or_else(|| LauncherError::Java(format!("Could not parse Java version from output: {combined}")))?;
    let major_version = parse_major_version(&version);
    let is_64bit = combined.contains("64-Bit") || combined.contains("x86_64") || combined.contains("aarch64");
    let vendor = if combined.contains("Temurin") || combined.contains("Adoptium") {
        "Eclipse Temurin"
    } else if combined.contains("Zulu") {
        "Azul Zulu"
    } else if combined.contains("GraalVM") {
        "GraalVM"
    } else if combined.contains("OpenJDK") {
        "OpenJDK"
    } else {
        "Java"
    }
    .to_string();

    Ok(JavaInstallation {
        path: path.to_path_buf(),
        version,
        major_version,
        vendor,
        is_64bit,
    })
}

pub fn pick_best_java_for_major<'a>(
    installations: &'a [JavaInstallation],
    required_major: u32,
) -> Option<&'a JavaInstallation> {
    if required_major <= 8 {
        return installations
            .iter()
            .find(|j| j.major_version == 8 && j.is_64bit)
            .or_else(|| installations.iter().find(|j| j.major_version == 8));
    }
    installations
        .iter()
        .find(|j| j.major_version == required_major && j.is_64bit)
        .or_else(|| {
            installations
                .iter()
                .filter(|j| j.major_version >= required_major && j.is_64bit)
                .min_by_key(|j| j.major_version)
        })
        .or_else(|| {
            installations
                .iter()
                .filter(|j| j.major_version >= required_major)
                .min_by_key(|j| j.major_version)
        })
}

pub fn pick_best_java<'a>(
    installations: &'a [JavaInstallation],
    mc_version: &str,
) -> Option<&'a JavaInstallation> {
    let required = recommended_java_major(mc_version);
    pick_best_java_for_major(installations, required)
}

fn mojang_platform_key() -> &'static str {
    if cfg!(target_os = "windows") {
        if cfg!(target_arch = "aarch64") {
            "windows-arm64"
        } else if cfg!(target_arch = "x86") {
            "windows-x86"
        } else {
            "windows-x64"
        }
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "mac-os-arm64"
        } else {
            "mac-os"
        }
    } else if cfg!(target_arch = "x86") {
        "linux-i386"
    } else {
        "linux"
    }
}

pub fn managed_java_bin(paths: &LauncherPaths, component: &str) -> PathBuf {
    let exe_name = if cfg!(windows) { "java.exe" } else { "java" };
    let base = paths.runtimes.join(component);
    let direct = base.join("bin").join(exe_name);
    if direct.exists() {
        return direct;
    }
    let mac = base
        .join("jre.bundle")
        .join("Contents")
        .join("Home")
        .join("bin")
        .join(exe_name);
    if mac.exists() {
        return mac;
    }
    direct
}

#[derive(Debug, Deserialize)]
struct MojangRuntimeManifest {
    files: HashMap<String, MojangRuntimeFile>,
}

#[derive(Debug, Deserialize)]
struct MojangRuntimeFile {
    #[serde(rename = "type")]
    entry_type: String,
    #[serde(default)]
    executable: bool,
    downloads: Option<MojangRuntimeDownloads>,
}

#[derive(Debug, Deserialize)]
struct MojangRuntimeDownloads {
    raw: Option<MojangRuntimeRaw>,
}

#[derive(Debug, Deserialize)]
struct MojangRuntimeRaw {
    url: String,
    sha1: String,
}

/// Automatically downloads Mojang's official managed Java runtime (e.g. `java-runtime-epsilon` = Java 25,
/// `java-runtime-delta` = Java 21, `java-runtime-gamma` = Java 17, `jre-legacy` = Java 8) for Win/Linux/macOS.
pub async fn ensure_mojang_java_runtime(
    client: &Client,
    paths: &LauncherPaths,
    component: &str,
    concurrency: usize,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
    log_tx: &UnboundedSender<String>,
) -> Result<PathBuf> {
    let existing = managed_java_bin(paths, component);
    if existing.exists() {
        return Ok(existing);
    }

    let _ = log_tx.send(format!(
        "[Java] Downloading official Mojang runtime '{component}' (one-time setup)..."
    ));
    let all_json: serde_json::Value = client
        .get(MOJANG_JAVA_MANIFEST_URL)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let plat = mojang_platform_key();
    let manifest_url = all_json
        .get(plat)
        .and_then(|p| p.get(component))
        .and_then(|arr| arr.as_array())
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("manifest"))
        .and_then(|m| m.get("url"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| {
            LauncherError::Java(format!(
                "Mojang runtime '{component}' not available for platform '{plat}'"
            ))
        })?;

    let rt_manifest: MojangRuntimeManifest = client
        .get(manifest_url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let root = paths.runtimes.join(component);
    fs::create_dir_all(&root)?;

    let mut tasks = Vec::new();
    let mut executables = Vec::new();
    for (rel_path, entry) in rt_manifest.files {
        let dest = root.join(&rel_path);
        match entry.entry_type.as_str() {
            "directory" => {
                let _ = fs::create_dir_all(&dest);
            }
            "file" => {
                if let Some(raw) = entry.downloads.and_then(|d| d.raw) {
                    if entry.executable {
                        executables.push(dest.clone());
                    }
                    tasks.push(DownloadTask {
                        url: raw.url,
                        dest,
                        sha1: Some(raw.sha1),
                        label: rel_path,
                    });
                }
            }
            _ => {}
        }
    }

    download_batch(client, tasks, concurrency, "Java Runtime", progress_tx).await?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for exe in executables {
            if let Ok(meta) = fs::metadata(&exe) {
                let mut perms = meta.permissions();
                perms.set_mode(0o755);
                let _ = fs::set_permissions(&exe, perms);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = executables;

    let bin = managed_java_bin(paths, component);
    if !bin.exists() {
        return Err(LauncherError::Java(format!(
            "Downloaded runtime '{component}' but java executable not found at {}",
            bin.display()
        )));
    }
    let _ = log_tx.send(format!("[Java] Ready: {}", bin.display()));
    Ok(bin)
}

fn extract_quoted_version(text: &str) -> Option<String> {
    let start = text.find('"')? + 1;
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn parse_major_version(ver: &str) -> u32 {
    let parts: Vec<&str> = ver.split(['.', '_', '-', '+']).collect();
    if let Some(first) = parts.first().and_then(|s| s.parse::<u32>().ok()) {
        if first == 1 {
            return parts.get(1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(8);
        }
        return first;
    }
    21
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_java_version_parsing() {
        assert_eq!(parse_major_version("1.8.0_412"), 8);
        assert_eq!(parse_major_version("17.0.11"), 17);
        assert_eq!(parse_major_version("21.0.4"), 21);
        assert_eq!(recommended_java_major("1.21.4"), 21);
        assert_eq!(recommended_java_major("1.20.4"), 17);
        assert_eq!(recommended_java_major("1.20.6"), 21);
        assert_eq!(recommended_java_major("1.12.2"), 8);
    }
}
