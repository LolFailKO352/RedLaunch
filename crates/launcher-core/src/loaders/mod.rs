pub mod forge;

use crate::instances::{InstanceConfig, ModLoaderKind};
use crate::minecraft::version::{Library, VersionMeta};
use crate::{LauncherError, LauncherPaths, Result};
use reqwest::Client;
use serde::Deserialize;
use std::path::Path;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone)]
pub struct LoaderVersionInfo {
    pub version: String,
    pub stable: bool,
}

#[derive(Debug, Deserialize)]
struct FabricLoaderListEntry {
    loader: FabricLoaderMeta,
}

#[derive(Debug, Deserialize)]
struct FabricLoaderMeta {
    version: String,
    #[serde(default)]
    stable: bool,
}

#[derive(Debug, Deserialize)]
struct LoaderProfileJson {
    #[serde(rename = "mainClass")]
    main_class: String,
    #[serde(default)]
    libraries: Vec<Library>,
    arguments: Option<crate::minecraft::version::ArgumentsBlock>,
}

/// Fetches available loader versions for a given Minecraft version & loader kind.
pub async fn fetch_loader_versions(
    client: &Client,
    loader: ModLoaderKind,
    mc_version: &str,
) -> Result<Vec<LoaderVersionInfo>> {
    match loader {
        ModLoaderKind::Vanilla => Ok(Vec::new()),
        ModLoaderKind::Fabric => {
            let url = format!(
                "https://meta.fabricmc.net/v2/versions/loader/{}",
                urlencoding::encode(mc_version)
            );
            let entries: Vec<FabricLoaderListEntry> =
                client.get(&url).send().await?.error_for_status()?.json().await?;
            Ok(entries
                .into_iter()
                .map(|e| LoaderVersionInfo {
                    version: e.loader.version,
                    stable: e.loader.stable,
                })
                .collect())
        }
        ModLoaderKind::Quilt => {
            let url = format!(
                "https://meta.quiltmc.org/v3/versions/loader/{}",
                urlencoding::encode(mc_version)
            );
            let entries: Vec<FabricLoaderListEntry> =
                client.get(&url).send().await?.error_for_status()?.json().await?;
            Ok(entries
                .into_iter()
                .map(|e| {
                    let stable = !e.loader.version.contains("beta");
                    LoaderVersionInfo {
                        version: e.loader.version,
                        stable,
                    }
                })
                .collect())
        }
        ModLoaderKind::Forge => {
            // Official Forge promotions slim JSON
            let url = "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
            let val: serde_json::Value =
                client.get(url).send().await?.error_for_status()?.json().await?;
            let mut out = Vec::new();
            if let Some(promos) = val.get("promos").and_then(|v| v.as_object()) {
                for (suffix, stable) in [("recommended", true), ("latest", false)] {
                    let key = format!("{mc_version}-{suffix}");
                    if let Some(ver) = promos.get(&key).and_then(|v| v.as_str()) {
                        if !out.iter().any(|x: &LoaderVersionInfo| x.version == ver) {
                            out.push(LoaderVersionInfo {
                                version: ver.to_string(),
                                stable,
                            });
                        }
                    }
                }
            }
            Ok(out)
        }
        ModLoaderKind::NeoForge => {
            let url = "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";
            let val: serde_json::Value =
                client.get(url).send().await?.error_for_status()?.json().await?;
            // NeoForge version prefix matches MC minor.patch (e.g. MC 1.21.4 -> 21.4.*)
            let mc_parts: Vec<&str> = mc_version.split('.').collect();
            let prefix = if mc_parts.len() >= 2 && mc_parts[0] == "1" {
                let patch = mc_parts.get(2).copied().unwrap_or("0");
                format!("{}.{}.", mc_parts[1], patch)
            } else {
                String::new()
            };
            let mut out: Vec<LoaderVersionInfo> = val
                .get("versions")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str())
                        .filter(|ver| prefix.is_empty() || ver.starts_with(&prefix))
                        .map(|ver| LoaderVersionInfo {
                            version: ver.to_string(),
                            stable: !ver.contains("beta"),
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.reverse();
            Ok(out)
        }
        ModLoaderKind::LiteLoader => Ok(vec![LoaderVersionInfo {
            version: format!("{mc_version}-SNAPSHOT"),
            stable: false,
        }]),
    }
}

/// Applies the mod loader's profile overlay (mainClass, libraries, JVM/game args) onto the base Vanilla `VersionMeta`.
pub async fn apply_loader_profile(
    client: &Client,
    paths: &LauncherPaths,
    instance: &InstanceConfig,
    java_bin: &Path,
    client_jar: &Path,
    meta: &mut VersionMeta,
    log_tx: &UnboundedSender<String>,
) -> Result<()> {
    match instance.loader {
        ModLoaderKind::Vanilla => Ok(()),
        ModLoaderKind::Fabric | ModLoaderKind::Quilt => {
            let loader_ver = match instance.loader_version.as_deref().filter(|s| !s.is_empty()) {
                Some(v) => v.to_string(),
                None => {
                    let versions = fetch_loader_versions(client, instance.loader, &instance.mc_version).await?;
                    versions
                        .into_iter()
                        .next()
                        .map(|v| v.version)
                        .ok_or_else(|| {
                            LauncherError::Loader(format!(
                                "No {} loader version found for Minecraft {}",
                                instance.loader.display_name(),
                                instance.mc_version
                            ))
                        })?
                }
            };

            let profile_url = match instance.loader {
                ModLoaderKind::Fabric => format!(
                    "https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
                    urlencoding::encode(&instance.mc_version),
                    urlencoding::encode(&loader_ver)
                ),
                ModLoaderKind::Quilt => format!(
                    "https://meta.quiltmc.org/v3/versions/loader/{}/{}/profile/json",
                    urlencoding::encode(&instance.mc_version),
                    urlencoding::encode(&loader_ver)
                ),
                _ => unreachable!(),
            };

            let _ = log_tx.send(format!(
                "[Loader] Fetching {} {} profile...",
                instance.loader.display_name(),
                loader_ver
            ));
            let profile: LoaderProfileJson = client
                .get(&profile_url)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;

            meta.main_class = profile.main_class;
            meta.libraries.extend(profile.libraries);
            if let Some(extra_args) = profile.arguments {
                if let Some(base_args) = &mut meta.arguments {
                    base_args.jvm.extend(extra_args.jvm);
                    base_args.game.extend(extra_args.game);
                }
            }
            Ok(())
        }
        ModLoaderKind::Forge | ModLoaderKind::NeoForge => {
            let loader_ver = match instance.loader_version.as_deref().filter(|s| !s.is_empty()) {
                Some(v) => v.to_string(),
                None => {
                    let versions = fetch_loader_versions(client, instance.loader, &instance.mc_version).await?;
                    versions
                        .into_iter()
                        .next()
                        .map(|v| v.version)
                        .ok_or_else(|| {
                            LauncherError::Loader(format!(
                                "No {} version found for Minecraft {}",
                                instance.loader.display_name(),
                                instance.mc_version
                            ))
                        })?
                }
            };
            forge::apply_forge_or_neoforge(
                client,
                paths,
                instance,
                &loader_ver,
                java_bin,
                client_jar,
                meta,
                log_tx,
            )
            .await
        }
        ModLoaderKind::LiteLoader => Err(LauncherError::Loader(
            "LiteLoader is legacy (MC <= 1.12.2) and planned for a future patch.".into(),
        )),
    }
}
