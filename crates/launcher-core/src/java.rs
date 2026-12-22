use crate::{LauncherError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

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

pub fn pick_best_java<'a>(
    installations: &'a [JavaInstallation],
    mc_version: &str,
) -> Option<&'a JavaInstallation> {
    let required = recommended_java_major(mc_version);
    // Prefer exact major match, then smallest >= required, then highest available
    installations
        .iter()
        .find(|j| j.major_version == required && j.is_64bit)
        .or_else(|| {
            installations
                .iter()
                .filter(|j| j.major_version >= required)
                .min_by_key(|j| j.major_version)
        })
        .or_else(|| installations.first())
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
