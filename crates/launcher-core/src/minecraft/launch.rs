use crate::accounts::Account;
use crate::config::LauncherConfig;
use crate::instances::{InstanceConfig, ModLoaderKind};
use crate::java::{
    detect_java_installations, ensure_mojang_java_runtime, managed_java_bin,
    pick_best_java_for_major, recommended_java_major,
};
use crate::loaders;
use crate::minecraft::download::{download_batch, download_file, extract_natives, DownloadTask, ProgressEvent};
use crate::minecraft::manifest::VersionManifest;
use crate::minecraft::version::{
    current_os_name, maven_to_path, rules_allow, AssetIndexFile, VersionMeta,
};
use crate::{LauncherError, LauncherPaths, Result};
use reqwest::Client;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::UnboundedSender;

pub struct RunningGame {
    pub child: Child,
}

/// Prepares all Minecraft + ModLoader files (client JAR, libraries, natives, assets)
/// and launches the game process with live stdout/stderr streaming.
pub async fn prepare_and_launch(
    client: &Client,
    paths: &LauncherPaths,
    global_cfg: &LauncherConfig,
    instance: &InstanceConfig,
    account: &Account,
    progress_tx: Option<UnboundedSender<ProgressEvent>>,
    log_tx: UnboundedSender<String>,
) -> Result<RunningGame> {
    let emit_progress = |stage: &str, cur: usize, tot: usize, msg: &str| {
        if let Some(tx) = &progress_tx {
            let _ = tx.send(ProgressEvent {
                stage: stage.to_string(),
                current: cur,
                total: tot,
                message: msg.to_string(),
            });
        }
    };

    let _ = log_tx.send(format!(
        "[Launcher] Preparing '{}' (Minecraft {} / {})...",
        instance.name,
        instance.mc_version,
        instance.loader.display_name()
    ));

    // 1. Fetch Mojang version manifest & version metadata FIRST so we know exact required Java version
    emit_progress("Metadata", 0, 1, "Fetching Mojang version manifest...");
    let manifest = VersionManifest::fetch(client, paths).await?;
    let entry = manifest
        .find(&instance.mc_version)
        .ok_or_else(|| LauncherError::Version(format!("Unknown Minecraft version '{}'", instance.mc_version)))?;

    let ver_dir = paths.versions.join(&instance.mc_version);
    fs::create_dir_all(&ver_dir)?;
    let ver_json_path = ver_dir.join(format!("{}.json", instance.mc_version));
    download_file(
        client,
        &DownloadTask {
            url: entry.url.clone(),
            dest: ver_json_path.clone(),
            sha1: entry.sha1.clone(),
            label: format!("{}.json", instance.mc_version),
        },
    )
    .await?;

    let mut meta: VersionMeta = serde_json::from_str(&fs::read_to_string(&ver_json_path)?)?;

    // 2. Resolve Java executable (matches version.json javaVersion; auto-downloads Mojang runtime if missing!)
    let java_bin = resolve_or_install_java(
        client,
        paths,
        instance,
        global_cfg,
        &meta,
        progress_tx.as_ref(),
        &log_tx,
    )
    .await?;
    let _ = log_tx.send(format!("[RedLaunch] Using Java: {}", java_bin.display()));

    // 3. Download client JAR first (Forge/NeoForge processors need the Vanilla client JAR)
    let client_jar = ver_dir.join(format!("{}.jar", instance.mc_version));
    if let Some(client_dl) = meta.downloads.as_ref().and_then(|d| d.client.as_ref()) {
        emit_progress("Client", 0, 1, "Downloading Minecraft client JAR...");
        download_file(
            client,
            &DownloadTask {
                url: client_dl.url.clone(),
                dest: client_jar.clone(),
                sha1: client_dl.sha1.clone(),
                label: format!("{}.jar", instance.mc_version),
            },
        )
        .await?;
    }

    // 4. Apply ModLoader overlay (Fabric / Quilt / Forge / NeoForge)
    if instance.loader != ModLoaderKind::Vanilla {
        emit_progress(
            "Mod Loader",
            0,
            1,
            &format!("Resolving {} profile...", instance.loader.display_name()),
        );
        loaders::apply_loader_profile(
            client,
            paths,
            instance,
            &java_bin,
            &client_jar,
            &mut meta,
            &log_tx,
        )
        .await?;
    }

    // 5. Collect & download libraries + natives
    let natives_dir = paths.instance_natives_dir(&instance.id);
    if natives_dir.exists() {
        let _ = fs::remove_dir_all(&natives_dir);
    }
    fs::create_dir_all(&natives_dir)?;
    for sub in ["java", "jna", "lwjgl", "netty"] {
        fs::create_dir_all(natives_dir.join(sub))?;
    }

    let mut lib_tasks = Vec::new();
    let mut classpath_entries: Vec<PathBuf> = Vec::new();
    let mut native_jars: Vec<PathBuf> = Vec::new();
    let os_key = current_os_name();

    for lib in &meta.libraries {
        if !rules_allow(&lib.rules) {
            continue;
        }

        // Primary artifact
        if let Some(artifact) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
            let rel = artifact
                .path
                .clone()
                .or_else(|| maven_to_path(&lib.name))
                .ok_or_else(|| LauncherError::Version(format!("Invalid library coord: {}", lib.name)))?;
            let dest = paths.libraries.join(&rel);
            lib_tasks.push(DownloadTask {
                url: artifact.url.clone(),
                dest: dest.clone(),
                sha1: artifact.sha1.clone(),
                label: lib.name.clone(),
            });
            classpath_entries.push(dest);
        } else if lib.downloads.is_none() {
            // Loader libraries (Fabric / Quilt) omit `downloads` and provide Maven `url` base + `name`.
            // Libraries with `downloads: Some(...)` and `artifact: None` are classifiers-only natives (e.g. LWJGL 2 / JInput)!
            if let Some(rel) = maven_to_path(&lib.name) {
                let base = lib
                    .url
                    .as_deref()
                    .unwrap_or("https://libraries.minecraft.net/")
                    .trim_end_matches('/');
                let url = format!("{base}/{rel}");
                let dest = paths.libraries.join(&rel);
                lib_tasks.push(DownloadTask {
                    url,
                    dest: dest.clone(),
                    sha1: None,
                    label: lib.name.clone(),
                });
                classpath_entries.push(dest);
            }
        }

        // OS-specific native classifier (for older MC versions <= 1.18)
        if let Some(natives_map) = &lib.natives {
            if let Some(classifier_tmpl) = natives_map.get(os_key) {
                let arch_bits = if cfg!(target_pointer_width = "64") { "64" } else { "32" };
                let classifier = classifier_tmpl.replace("${arch}", arch_bits);
                if let Some(native_art) = lib
                    .downloads
                    .as_ref()
                    .and_then(|d| d.classifiers.as_ref())
                    .and_then(|c| c.get(&classifier))
                {
                    let rel = native_art
                        .path
                        .clone()
                        .unwrap_or_else(|| format!("natives/{classifier}.jar"));
                    let dest = paths.libraries.join(&rel);
                    lib_tasks.push(DownloadTask {
                        url: native_art.url.clone(),
                        dest: dest.clone(),
                        sha1: native_art.sha1.clone(),
                        label: format!("{} ({})", lib.name, classifier),
                    });
                    native_jars.push(dest);
                }
            }
        }
    }

    let _ = log_tx.send(format!("[Launcher] Verifying {} libraries...", lib_tasks.len()));
    download_batch(
        client,
        lib_tasks,
        global_cfg.max_concurrent_downloads,
        "Libraries",
        progress_tx.as_ref(),
    )
    .await?;

    for njar in &native_jars {
        extract_natives(njar, &natives_dir)?;
    }

    classpath_entries.push(client_jar);

    let game_dir = paths.instance_minecraft_dir(&instance.id);
    fs::create_dir_all(&game_dir)?;

    // 6. Download asset index & assets (including virtual/legacy asset mapping for Alpha/Beta/pre-1.6)
    let mut game_assets_dir = paths.assets.clone();
    let asset_index_id = if let Some(ai) = &meta.asset_index {
        let index_path = paths.assets_indexes_dir().join(format!("{}.json", ai.id));
        download_file(
            client,
            &DownloadTask {
                url: ai.url.clone(),
                dest: index_path.clone(),
                sha1: Some(ai.sha1.clone()),
                label: format!("asset-index-{}.json", ai.id),
            },
        )
        .await?;

        let index_file: AssetIndexFile = serde_json::from_str(&fs::read_to_string(&index_path)?)?;
        let mut asset_tasks = Vec::with_capacity(index_file.objects.len());
        for (name, obj) in &index_file.objects {
            let prefix = &obj.hash[..2];
            let dest = paths.assets_objects_dir().join(prefix).join(&obj.hash);
            if dest.exists() {
                continue;
            }
            asset_tasks.push(DownloadTask {
                url: format!(
                    "https://resources.download.minecraft.net/{prefix}/{}",
                    obj.hash
                ),
                dest,
                sha1: Some(obj.hash.clone()),
                label: name.clone(),
            });
        }
        if !asset_tasks.is_empty() {
            let _ = log_tx.send(format!("[Launcher] Downloading {} missing assets...", asset_tasks.len()));
            download_batch(
                client,
                asset_tasks,
                global_cfg.max_concurrent_downloads,
                "Assets",
                progress_tx.as_ref(),
            )
            .await?;
        }

        if index_file.is_virtual || index_file.map_to_resources {
            let target_dir = if index_file.map_to_resources {
                game_dir.join("resources")
            } else {
                paths.assets.join("virtual").join(&ai.id)
            };
            for (name, obj) in &index_file.objects {
                let prefix = &obj.hash[..2];
                let src = paths.assets_objects_dir().join(prefix).join(&obj.hash);
                let dst = target_dir.join(name);
                if src.exists() && !dst.exists() {
                    if let Some(parent) = dst.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::copy(&src, &dst);
                }
            }
            game_assets_dir = target_dir;
        }
        ai.id.clone()
    } else {
        meta.assets.clone().unwrap_or_else(|| "legacy".to_string())
    };

    // 7. Build JVM & Game command line

    let cp_sep = if cfg!(windows) { ";" } else { ":" };
    let classpath = classpath_entries
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join(cp_sep);

    let mut vars: HashMap<&str, String> = HashMap::new();
    vars.insert("auth_player_name", account.username.clone());
    vars.insert("version_name", meta.id.clone());
    vars.insert("game_directory", game_dir.to_string_lossy().to_string());
    vars.insert("assets_root", paths.assets.to_string_lossy().to_string());
    vars.insert("game_assets", game_assets_dir.to_string_lossy().to_string());
    vars.insert("assets_index_name", asset_index_id);
    vars.insert("auth_uuid", account.uuid.clone());
    vars.insert("auth_access_token", account.access_token.clone());
    vars.insert(
        "auth_session",
        format!("token:{}:{}", account.access_token, account.uuid),
    );
    vars.insert("clientid", "0".to_string());
    vars.insert("auth_xuid", "0".to_string());
    vars.insert("user_type", account.user_type().to_string());
    vars.insert("version_type", "RedLaunch".to_string());
    vars.insert("natives_directory", natives_dir.to_string_lossy().to_string());
    vars.insert("launcher_name", "RedLaunch".to_string());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").to_string());
    vars.insert("classpath", classpath.clone());
    vars.insert("user_properties", "{}".to_string());

    let min_mem = instance.min_memory_mb.unwrap_or(global_cfg.default_min_memory_mb);
    let max_mem = instance.max_memory_mb.unwrap_or(global_cfg.default_max_memory_mb);
    let jvm_extra = instance
        .jvm_args
        .as_deref()
        .unwrap_or(global_cfg.default_jvm_args.as_str());

    let mut args: Vec<String> = Vec::new();
    args.push(format!("-Xms{min_mem}M"));
    args.push(format!("-Xmx{max_mem}M"));
    for tok in jvm_extra.split_whitespace() {
        args.push(tok.to_string());
    }

    #[cfg(target_os = "macos")]
    args.push("-XstartOnFirstThread".to_string());

    if let Some(arg_block) = &meta.arguments {
        let jvm_args = collect_args(&arg_block.jvm, &vars);
        if jvm_args.is_empty() {
            args.push(format!("-Djava.library.path={}", natives_dir.display()));
            args.push("-cp".to_string());
            args.push(classpath);
        } else {
            args.extend(jvm_args);
        }
        args.push(meta.main_class.clone());
        args.extend(collect_args(&arg_block.game, &vars));
    } else {
        args.push(format!("-Djava.library.path={}", natives_dir.display()));
        args.push("-cp".to_string());
        args.push(classpath);
        args.push(meta.main_class.clone());
        if let Some(legacy) = &meta.minecraft_arguments {
            for tok in legacy.split_whitespace() {
                args.push(substitute_vars(tok, &vars));
            }
        }
    }

    emit_progress("Launching", 1, 1, "Starting Minecraft...");
    let _ = log_tx.send(format!("[Launcher] Main class: {}", meta.main_class));

    let mut cmd = Command::new(&java_bin);
    cmd.args(&args)
        .current_dir(&game_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| LauncherError::Java(format!("Failed to launch Java process: {e}")))?;

    if let Some(stdout) = child.stdout.take() {
        let tx = log_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        let tx = log_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(format!("[ERR] {line}"));
            }
        });
    }

    Ok(RunningGame { child })
}

async fn resolve_or_install_java(
    client: &Client,
    paths: &LauncherPaths,
    instance: &InstanceConfig,
    global: &LauncherConfig,
    meta: &VersionMeta,
    progress_tx: Option<&UnboundedSender<ProgressEvent>>,
    log_tx: &UnboundedSender<String>,
) -> Result<PathBuf> {
    if let Some(p) = instance.java_path.as_deref().filter(|s| !s.trim().is_empty()) {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return Ok(pb);
        }
    }
    if let Some(p) = global.default_java_path.as_deref().filter(|s| !s.trim().is_empty()) {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return Ok(pb);
        }
    }

    let required_major = meta
        .java_version
        .as_ref()
        .map(|jv| jv.major_version)
        .unwrap_or_else(|| recommended_java_major(&instance.mc_version));
    let component = meta
        .java_version
        .as_ref()
        .map(|jv| jv.component.as_str())
        .unwrap_or(match required_major {
            0..=8 => "jre-legacy",
            9..=16 => "java-runtime-alpha",
            17..=20 => "java-runtime-gamma",
            21..=24 => "java-runtime-delta",
            _ => "java-runtime-epsilon",
        });

    // 1. Reuse previously downloaded Mojang managed runtime if present
    let managed = managed_java_bin(paths, component);
    if managed.exists() {
        return Ok(managed);
    }

    // 2. Check locally installed system Javas matching required major version
    let found = detect_java_installations();
    if let Some(best) = pick_best_java_for_major(&found, required_major) {
        return Ok(best.path.clone());
    }

    // 3. Auto-download official Mojang Java runtime (zero manual Java setup!)
    let _ = log_tx.send(format!(
        "[RedLaunch] Minecraft {} requires Java {} ({}). Auto-downloading official Mojang runtime...",
        instance.mc_version, required_major, component
    ));
    ensure_mojang_java_runtime(
        client,
        paths,
        component,
        global.max_concurrent_downloads,
        progress_tx,
        log_tx,
    )
    .await
}

fn collect_args(items: &[serde_json::Value], vars: &HashMap<&str, String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        if let Some(s) = item.as_str() {
            out.push(substitute_vars(s, vars));
        } else if let Some(obj) = item.as_object() {
            let rules: Vec<crate::minecraft::version::Rule> = obj
                .get("rules")
                .and_then(|r| serde_json::from_value(r.clone()).ok())
                .unwrap_or_default();
            if !rules_allow(&rules) {
                continue;
            }
            if let Some(val) = obj.get("value") {
                if let Some(s) = val.as_str() {
                    out.push(substitute_vars(s, vars));
                } else if let Some(arr) = val.as_array() {
                    for v in arr {
                        if let Some(s) = v.as_str() {
                            out.push(substitute_vars(s, vars));
                        }
                    }
                }
            }
        }
    }
    out
}

fn substitute_vars(input: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = input.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("${{{k}}}"), v);
    }
    out
}
