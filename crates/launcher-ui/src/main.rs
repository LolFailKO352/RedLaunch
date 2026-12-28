#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

use launcher_core::accounts::{
    refresh_microsoft_account, sign_in_microsoft_browser, Account, AccountKind, AccountStore,
};
use launcher_core::config::LauncherConfig;
use launcher_core::instances::{
    inspect_archive_kind, ContentFolder, ImportArchiveKind, InstanceConfig, InstanceManager,
    ModLoaderKind,
};
use launcher_core::java::detect_java_installations;
use launcher_core::minecraft::download::ProgressEvent;
use launcher_core::minecraft::launch::prepare_and_launch;
use launcher_core::minecraft::manifest::VersionManifest;
use launcher_core::providers::{
    fetch_project_details, install_content_from_provider, install_modpack_from_provider, modrinth,
    other, search_catalog, ContentKind, ProviderKind, SearchQuery,
};
use launcher_core::reviews::ReviewStore;
use launcher_core::updater::{
    check_for_updates, download_update, UpdateInfo, CURRENT_VERSION,
};
use launcher_core::LauncherPaths;
use reqwest::Client;
use sha1::{Digest, Sha1};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

struct AppState {
    paths: LauncherPaths,
    config: Mutex<LauncherConfig>,
    accounts: Mutex<AccountStore>,
    reviews: Mutex<ReviewStore>,
    instances: Mutex<Vec<InstanceConfig>>,
    filtered_instances: Mutex<Vec<InstanceConfig>>,
    manifest: Mutex<Option<VersionManifest>>,
    latest_update: Mutex<Option<UpdateInfo>>,
    detail_load_seq: AtomicU64,
    catalog_load_seq: AtomicU64,
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    client: Client,
}

impl AppState {
    fn new() -> anyhow::Result<Self> {
        let paths = LauncherPaths::detect()?;
        let config = LauncherConfig::load(&paths)?;
        let accounts = AccountStore::load(&paths)?;
        let reviews = ReviewStore::load(&paths)?;
        let inst_mgr = InstanceManager::new(paths.clone());
        let instances = inst_mgr.list()?;
        let client = Client::builder()
            .user_agent(format!("RedLaunch/{CURRENT_VERSION}"))
            .build()?;

        Ok(Self {
            paths,
            config: Mutex::new(config),
            accounts: Mutex::new(accounts),
            reviews: Mutex::new(reviews),
            filtered_instances: Mutex::new(instances.clone()),
            instances: Mutex::new(instances),
            manifest: Mutex::new(None),
            latest_update: Mutex::new(None),
            detail_load_seq: AtomicU64::new(0),
            catalog_load_seq: AtomicU64::new(0),
            kill_tx: Mutex::new(None),
            client,
        })
    }
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let rt = Arc::new(tokio::runtime::Runtime::new()?);
    let state = Arc::new(AppState::new()?);

    let ui = MainWindow::new()?;

    // Populate initial UI state instantaneously (zero blocking on main thread)
    ui.set_app_version(CURRENT_VERSION.into());
    sync_instances_to_ui(&ui, &state);
    sync_accounts_to_ui(&ui, &state);
    sync_settings_to_ui(&ui, &state);

    // Optional background update check on startup
    if state.config.lock().unwrap().auto_check_updates {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        rt.spawn(async move {
            if let Ok(info) = check_for_updates(&state.client).await {
                *state.latest_update.lock().unwrap() = Some(info.clone());
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        apply_update_info_to_ui(&ui, &info);
                    }
                });
            }
        });
    }

    // Async background Java scan
    {
        let ui_weak = ui.as_weak();
        rt.spawn_blocking(move || {
            let javas = detect_java_installations();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    let items: Vec<JavaItemUi> = javas
                        .into_iter()
                        .map(|j| JavaItemUi {
                            label: j.display_label().into(),
                            path: j.path.to_string_lossy().to_string().into(),
                        })
                        .collect();
                    ui.set_detected_javas(ModelRc::new(VecModel::from(items)));
                }
            });
        });
    }

    // Background fetch of Mojang version manifest + featured Modrinth modpacks
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        rt.spawn(async move {
            if let Ok(manifest) = VersionManifest::fetch(&state.client, &state.paths).await {
                *state.manifest.lock().unwrap() = Some(manifest);
                let ui_c = ui_weak.clone();
                let state_c = Arc::clone(&state);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_c.upgrade() {
                        sync_mc_versions_to_ui(&ui, &state_c);
                    }
                });
            }

            // Preload popular Modrinth modpacks so Discover tab opens populated
            let seq = state.catalog_load_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let cfg = state.config.lock().unwrap().clone();
            let q = SearchQuery {
                query: String::new(),
                provider: ProviderKind::Modrinth,
                kind: ContentKind::Modpack,
                mc_version: None,
                loader: None,
                limit: 20,
            };
            if let Ok(items) = search_catalog(&state.client, &cfg, &q).await {
                if state.catalog_load_seq.load(Ordering::SeqCst) != seq {
                    return;
                }
                let icon_urls: Vec<(usize, String)> = items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, it)| it.icon_url.clone().map(|u| (i, u)))
                    .collect();
                let ui_c = ui_weak.clone();
                let state_c = Arc::clone(&state);
                let _ = slint::invoke_from_event_loop(move || {
                    if state_c.catalog_load_seq.load(Ordering::SeqCst) != seq {
                        return;
                    }
                    if let Some(ui) = ui_c.upgrade() {
                        let ui_items: Vec<CatalogItemUi> = items
                            .into_iter()
                            .map(|it| CatalogItemUi {
                                id: it.id.into(),
                                provider: it.provider.display_name().into(),
                                title: it.title.into(),
                                author: it.author.into(),
                                description: it.description.into(),
                                downloads: format_downloads(it.downloads).into(),
                                content_kind: "Modpacks".into(),
                                is_modpack: true,
                                has_icon: false,
                                icon: Image::default(),
                                install_state: "".into(),
                            })
                            .collect();
                        ui.set_catalog_items(ModelRc::new(VecModel::from(ui_items)));
                        ui.set_status_text("Ready".into());
                    }
                });
                spawn_icon_loader(
                    ui_weak.clone(),
                    Arc::clone(&state),
                    seq,
                    icon_urls,
                );
            }
        });
    }

    // === Instance callbacks ===
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_refresh_instances(move || {
            if let Some(ui) = ui_weak.upgrade() {
                if let Ok(list) = InstanceManager::new(state.paths.clone()).list() {
                    *state.instances.lock().unwrap() = list;
                    sync_instances_to_ui(&ui, &state);
                    ui.set_status_text("Instances refreshed".into());
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_filter_instances(move |_q| {
            if let Some(ui) = ui_weak.upgrade() {
                sync_instances_to_ui(&ui, &state);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_select_instance(move |idx| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_selected_instance_index(idx);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_refresh_mc_versions(move || {
            if let Some(ui) = ui_weak.upgrade() {
                sync_mc_versions_to_ui(&ui, &state);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_create_instance(move |name, group, mc_ver, loader_str| {
            if let Some(ui) = ui_weak.upgrade() {
                let ver_trimmed = mc_ver.trim().to_string();
                if ver_trimmed.is_empty() {
                    ui.set_new_inst_error("Please select a Minecraft version from the list first.".into());
                    return;
                }
                let mgr = InstanceManager::new(state.paths.clone());
                let loader = ModLoaderKind::from_label(loader_str.as_str());

                // Auto-name if left blank, and avoid name collisions cleanly
                let mut final_name = name.trim().to_string();
                if final_name.is_empty() {
                    let base = if loader == ModLoaderKind::Vanilla {
                        format!("Minecraft {ver_trimmed}")
                    } else {
                        format!("Minecraft {ver_trimmed} ({})", loader.display_name())
                    };
                    let existing: Vec<String> = state
                        .instances
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|i| i.name.to_ascii_lowercase())
                        .collect();
                    if !existing.contains(&base.to_ascii_lowercase()) {
                        final_name = base;
                    } else {
                        let mut n = 2u32;
                        loop {
                            let cand = format!("{base} {n}");
                            if !existing.contains(&cand.to_ascii_lowercase()) {
                                final_name = cand;
                                break;
                            }
                            n += 1;
                        }
                    }
                }

                match mgr.create(
                    final_name,
                    group.to_string(),
                    ver_trimmed,
                    loader,
                    None,
                ) {
                    Ok(inst) => {
                        let created_id = inst.id.clone();
                        if let Ok(list) = mgr.list() {
                            *state.instances.lock().unwrap() = list;
                        }
                        sync_instances_to_ui(&ui, &state);
                        // Select the newly created instance automatically
                        if let Some(pos) = state
                            .filtered_instances
                            .lock()
                            .unwrap()
                            .iter()
                            .position(|i| i.id == created_id)
                        {
                            ui.set_selected_instance_index(pos as i32);
                        }
                        ui.set_new_inst_name("".into());
                        ui.set_new_inst_error("".into());
                        ui.set_show_new_instance(false);
                        ui.set_status_text(format!("Created instance '{}'", inst.name).into());
                    }
                    Err(e) => {
                        let msg = format!("Could not create instance: {e}");
                        ui.set_new_inst_error(msg.clone().into());
                        ui.set_status_text(msg.into());
                    }
                }
            }
        });
    }

    // === Import Instance / Modpack callbacks ===
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_open_import_panel(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_import_error("".into());
                sync_export_archives_to_ui(&ui, &state);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let rt = Arc::clone(&rt);
        ui.on_browse_import_file(move || {
            let ui_c = ui_weak.clone();
            rt.spawn(async move {
                let picked = rfd::AsyncFileDialog::new()
                    .set_title("Select RedLaunch Backup (.zip) or Modpack (.mrpack / .zip)")
                    .add_filter("Minecraft Archives (*.zip, *.mrpack)", &["zip", "mrpack"])
                    .pick_file()
                    .await;
                if let Some(handle) = picked {
                    let path_str = handle.path().to_string_lossy().to_string();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_c.upgrade() {
                            ui.set_import_file_path(path_str.into());
                            ui.set_import_error("".into());
                        }
                    });
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_open_exports_folder(move || {
            let dir = state.paths.root().join("exports");
            let _ = std::fs::create_dir_all(&dir);
            if let Err(e) = open::that(&dir) {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status_text(format!("Failed to open exports folder: {e}").into());
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_import_instance_archive(move |raw_path, custom_name| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let trimmed = raw_path.trim().trim_matches('"').to_string();
            if trimmed.is_empty() {
                ui.set_import_error("Please choose a .zip or .mrpack file first.".into());
                return;
            }
            let path = std::path::PathBuf::from(&trimmed);
            let kind = match inspect_archive_kind(&path) {
                Ok(k) => k,
                Err(e) => {
                    ui.set_import_error(format!("{e}").into());
                    return;
                }
            };

            let custom_opt = {
                let c = custom_name.trim();
                if c.is_empty() { None } else { Some(c.to_string()) }
            };

            ui.set_import_busy(true);
            ui.set_import_error("".into());
            ui.set_progress_visible(true);
            ui.set_progress_value(0.0);
            ui.set_status_text(format!("Importing {}...", kind.label()).into());

            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);
            rt.spawn(async move {
                let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<ProgressEvent>();
                let ui_prog = ui_weak_task.clone();
                tokio::spawn(async move {
                    while let Some(ev) = prog_rx.recv().await {
                        let frac = if ev.total > 0 { ev.current as f32 / ev.total as f32 } else { 0.0 };
                        let txt = format!("{}: {}/{} ({})", ev.stage, ev.current, ev.total, ev.message);
                        let ui_c = ui_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_progress_value(frac);
                                ui.set_status_text(txt.into());
                            }
                        });
                    }
                });

                let cfg = state.config.lock().unwrap().clone();
                let import_res: launcher_core::Result<(InstanceConfig, Vec<launcher_core::providers::BlockedMod>)> = match kind {
                    ImportArchiveKind::RedLaunchBackup => {
                        let paths = state.paths.clone();
                        let path_c = path.clone();
                        let custom_c = custom_opt.clone();
                        tokio::task::spawn_blocking(move || {
                            InstanceManager::new(paths)
                                .import_zip_with_name(&path_c, custom_c.as_deref())
                                .map(|inst| (inst, Vec::new()))
                        })
                        .await
                        .unwrap_or_else(|e| Err(launcher_core::LauncherError::Other(e.to_string())))
                    }
                    ImportArchiveKind::ModrinthMrpack => {
                        modrinth::install_local_mrpack(
                            &state.client,
                            &state.paths,
                            &path,
                            custom_opt,
                            None,
                            cfg.max_concurrent_downloads,
                            Some(&prog_tx),
                        )
                        .await
                        .map(|inst| (inst, Vec::new()))
                    }
                    ImportArchiveKind::CurseForgeModpack => {
                        other::install_local_curseforge_modpack(
                            &state.client,
                            &cfg,
                            &state.paths,
                            &path,
                            custom_opt,
                            None,
                            Some(&prog_tx),
                        )
                        .await
                        .map(|out| (out.instance, out.blocked_mods))
                    }
                };

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak_task.upgrade() {
                        ui.set_import_busy(false);
                        ui.set_progress_visible(false);
                        match import_res {
                            Ok((inst, blocked)) => {
                                let imported_id = inst.id.clone();
                                if let Ok(list) = InstanceManager::new(state.paths.clone()).list() {
                                    *state.instances.lock().unwrap() = list;
                                }
                                sync_instances_to_ui(&ui, &state);
                                if let Some(pos) = state
                                    .filtered_instances
                                    .lock()
                                    .unwrap()
                                    .iter()
                                    .position(|i| i.id == imported_id)
                                {
                                    ui.set_selected_instance_index(pos as i32);
                                }
                                if !blocked.is_empty() {
                                    let bms: Vec<BlockedModUi> = blocked
                                        .into_iter()
                                        .map(|b| BlockedModUi {
                                            name: b.name.into(),
                                            url: b.url.into(),
                                        })
                                        .collect();
                                    ui.set_blocked_mods(ModelRc::new(VecModel::from(bms)));
                                }
                                ui.set_import_file_path("".into());
                                ui.set_import_custom_name("".into());
                                ui.set_import_error("".into());
                                ui.set_show_import_instance(false);
                                ui.set_status_text(
                                    format!("Imported '{}' ({})", inst.name, kind.label()).into(),
                                );
                            }
                            Err(e) => {
                                let msg = format!("Import failed: {e}");
                                ui.set_import_error(msg.clone().into());
                                ui.set_status_text(msg.into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_open_edit_instance(move || {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let g = state.config.lock().unwrap().clone();
                    ui.set_edit_inst_name(inst.name.into());
                    ui.set_edit_inst_group(inst.group.into());
                    ui.set_edit_inst_loader(inst.loader.display_name().into());
                    ui.set_edit_inst_min_ram(inst.min_memory_mb.unwrap_or(g.default_min_memory_mb) as i32);
                    ui.set_edit_inst_max_ram(inst.max_memory_mb.unwrap_or(g.default_max_memory_mb) as i32);
                    ui.set_edit_inst_java(inst.java_path.unwrap_or_default().into());
                    ui.set_edit_inst_jvm_args(inst.jvm_args.unwrap_or_default().into());
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_save_edit_instance(move |name, group, loader_str, min_ram, max_ram, java, jvm_args| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(mut inst) = selected_instance(&ui, &state) {
                    if !name.trim().is_empty() {
                        inst.name = name.trim().to_string();
                    }
                    inst.group = if group.trim().is_empty() {
                        "Default".to_string()
                    } else {
                        group.trim().to_string()
                    };
                    let new_loader = ModLoaderKind::from_label(loader_str.as_str());
                    if inst.loader != new_loader {
                        inst.loader = new_loader;
                        inst.loader_version = None;
                    }
                    inst.min_memory_mb = Some(min_ram.max(512) as u32);
                    inst.max_memory_mb = Some(max_ram.max(min_ram).max(1024) as u32);
                    inst.java_path = if java.trim().is_empty() {
                        None
                    } else {
                        Some(java.trim().to_string())
                    };
                    inst.jvm_args = if jvm_args.trim().is_empty() {
                        None
                    } else {
                        Some(jvm_args.trim().to_string())
                    };

                    let mgr = InstanceManager::new(state.paths.clone());
                    match mgr.save(&inst) {
                        Ok(()) => {
                            if let Ok(list) = mgr.list() {
                                *state.instances.lock().unwrap() = list;
                            }
                            sync_instances_to_ui(&ui, &state);
                            ui.set_show_edit_instance(false);
                            ui.set_status_text(format!("Saved settings for '{}'", inst.name).into());
                        }
                        Err(e) => ui.set_status_text(format!("Save error: {e}").into()),
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_duplicate_selected(move || {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let mgr = InstanceManager::new(state.paths.clone());
                    let copy_name = format!("{} Copy", inst.name);
                    match mgr.duplicate(&inst.id, copy_name) {
                        Ok(created) => {
                            if let Ok(list) = mgr.list() {
                                *state.instances.lock().unwrap() = list;
                            }
                            sync_instances_to_ui(&ui, &state);
                            ui.set_status_text(format!("Duplicated as '{}'", created.name).into());
                        }
                        Err(e) => ui.set_status_text(format!("Duplicate error: {e}").into()),
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_export_selected(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let Some(inst) = selected_instance(&ui, &state) else { return };
            let dest_dir = state.paths.root().join("exports");
            let dest_zip = dest_dir.join(format!("{}.zip", inst.id));
            ui.set_status_text(format!("Exporting '{}'...", inst.name).into());
            let ui_c = ui.as_weak();
            let paths = state.paths.clone();
            rt.spawn_blocking(move || {
                let res = InstanceManager::new(paths).export_zip(&inst.id, &dest_zip);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_c.upgrade() {
                        match res {
                            Ok(path) => {
                                let _ = open::that(&dest_dir);
                                ui.set_status_text(format!("Exported to {}", path.display()).into());
                            }
                            Err(e) => ui.set_status_text(format!("Export failed: {e}").into()),
                        }
                    }
                });
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_delete_selected(move || {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let mgr = InstanceManager::new(state.paths.clone());
                    match mgr.delete(&inst.id) {
                        Ok(()) => {
                            if let Ok(list) = mgr.list() {
                                *state.instances.lock().unwrap() = list;
                            }
                            ui.set_selected_instance_index(-1);
                            sync_instances_to_ui(&ui, &state);
                            ui.set_status_text(format!("Deleted '{}'", inst.name).into());
                        }
                        Err(e) => ui.set_status_text(format!("Delete error: {e}").into()),
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_open_instance_folder(move || {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let dir = state.paths.instance_minecraft_dir(&inst.id);
                    let _ = std::fs::create_dir_all(&dir);
                    if let Err(e) = open::that(&dir) {
                        ui.set_status_text(format!("Failed to open folder: {e}").into());
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_clear_blocked_mods(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_blocked_mods(ModelRc::new(VecModel::from(Vec::<BlockedModUi>::new())));
            }
        });
    }

    // === Instance Content Manager callbacks (Mods / Resource Packs / Shaders / Worlds) ===
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_load_content_for_selected(move |tab_label| {
            if let Some(ui) = ui_weak.upgrade() {
                sync_content_to_ui(&ui, &state, ContentFolder::from_label(tab_label.as_str()));
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_open_content_subfolder(move |tab_label| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let mgr = InstanceManager::new(state.paths.clone());
                    let dir = mgr.content_dir(&inst.id, ContentFolder::from_label(tab_label.as_str()));
                    let _ = std::fs::create_dir_all(&dir);
                    if let Err(e) = open::that(&dir) {
                        ui.set_status_text(format!("Failed to open folder: {e}").into());
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_toggle_content_item(move |tab_label, file_name| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let folder = ContentFolder::from_label(tab_label.as_str());
                    let mgr = InstanceManager::new(state.paths.clone());
                    if let Err(e) = mgr.toggle_content(&inst.id, folder, file_name.as_str()) {
                        ui.set_status_text(format!("Toggle failed: {e}").into());
                    }
                    sync_content_to_ui(&ui, &state, folder);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_delete_content_item(move |tab_label, file_name| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let folder = ContentFolder::from_label(tab_label.as_str());
                    let mgr = InstanceManager::new(state.paths.clone());
                    if let Err(e) = mgr.delete_content(&inst.id, folder, file_name.as_str()) {
                        ui.set_status_text(format!("Delete failed: {e}").into());
                    }
                    sync_content_to_ui(&ui, &state, folder);
                }
            }
        });
    }

    // === Launch & Kill callbacks ===
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_launch_selected(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let Some(inst) = selected_instance(&ui, &state) else {
                ui.set_status_text("Select an instance first".into());
                return;
            };
            let account = state.accounts.lock().unwrap().active().cloned();
            let Some(mut account) = account else {
                ui.set_status_text("Sign in with Microsoft or add an Offline account first!".into());
                ui.set_active_tab(2);
                return;
            };

            ui.set_game_running(true);
            ui.set_progress_visible(true);
            ui.set_progress_value(0.0);
            ui.set_status_text(format!("Preparing {}...", inst.name).into());
            if state.config.lock().unwrap().show_console_on_launch {
                ui.set_active_tab(3);
            }

            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);
            rt.spawn(async move {
                if account.kind == AccountKind::Microsoft && account.is_expired() {
                    let maybe_cid = state.config.lock().unwrap().effective_ms_client_id();
                    if let Some(cid) = maybe_cid {
                        if let Ok(refreshed) =
                            refresh_microsoft_account(&state.client, &cid, &account).await
                        {
                            let mut store = state.accounts.lock().unwrap();
                            store.add_or_update(refreshed.clone());
                            let _ = store.save(&state.paths);
                            account = refreshed;
                        }
                    }
                }

                let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<ProgressEvent>();
                let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();

                let ui_prog = ui_weak_task.clone();
                tokio::spawn(async move {
                    while let Some(ev) = prog_rx.recv().await {
                        let frac = if ev.total > 0 { ev.current as f32 / ev.total as f32 } else { 0.0 };
                        let text = format!("{}: {}/{} ({})", ev.stage, ev.current, ev.total, ev.message);
                        let ui_c = ui_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_progress_value(frac);
                                ui.set_status_text(text.into());
                            }
                        });
                    }
                });

                let ui_log = ui_weak_task.clone();
                tokio::spawn(async move {
                    while let Some(line) = log_rx.recv().await {
                        let ui_c = ui_log.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                let mut cur = ui.get_console_log().to_string();
                                if cur.len() > 60_000 {
                                    cur = cur.split_off(cur.len() - 40_000);
                                }
                                cur.push_str(&line);
                                cur.push('\n');
                                ui.set_console_log(cur.into());
                            }
                        });
                    }
                });

                let global_cfg = state.config.lock().unwrap().clone();
                match prepare_and_launch(
                    &state.client,
                    &state.paths,
                    &global_cfg,
                    &inst,
                    &account,
                    Some(prog_tx),
                    log_tx.clone(),
                )
                .await
                {
                    Ok(mut running) => {
                        let (kill_tx, kill_rx) = oneshot::channel::<()>();
                        *state.kill_tx.lock().unwrap() = Some(kill_tx);

                        let ui_c = ui_weak_task.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_progress_visible(false);
                                ui.set_status_text(format!("Running {}", inst.name).into());
                            }
                        });

                        let (exit_msg, failed) = tokio::select! {
                            status = running.child.wait() => {
                                match status {
                                    Ok(s) => (format!("[RedLaunch] Minecraft exited with {s}"), !s.success()),
                                    Err(e) => (format!("[RedLaunch] Wait error: {e}"), true),
                                }
                            }
                            _ = kill_rx => {
                                let _ = running.child.kill().await;
                                ("[RedLaunch] Minecraft process killed by user.".to_string(), false)
                            }
                        };
                        let _ = log_tx.send(exit_msg.clone());
                        *state.kill_tx.lock().unwrap() = None;
                        let ui_c = ui_weak_task.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_game_running(false);
                                ui.set_status_text(exit_msg.into());
                                if failed {
                                    ui.set_active_tab(3);
                                }
                            }
                        });
                    }
                    Err(e) => {
                        let msg = format!("Launch failed: {e}");
                        let _ = log_tx.send(format!("[ERROR] {msg}"));
                        let ui_c = ui_weak_task.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_game_running(false);
                                ui.set_progress_visible(false);
                                ui.set_status_text(msg.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let state = Arc::clone(&state);
        ui.on_kill_game(move || {
            if let Some(tx) = state.kill_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
        });
    }

    // === Discover, Project Details & User Reviews ===
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_search_catalog(move |provider_str, kind_str, query_str| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let provider = ProviderKind::from_label(provider_str.as_str());
            let kind = ContentKind::from_label(kind_str.as_str());
            let kind_label = kind_str.to_string();
            let filter_by_inst = ui.get_browser_filter_by_instance();
            let target_inst = selected_instance(&ui, &state);

            let (mc_ver, loader) = if filter_by_inst && kind != ContentKind::Modpack {
                match (&target_inst, kind) {
                    (Some(i), ContentKind::Mod) => (
                        Some(i.mc_version.clone()),
                        if i.loader == ModLoaderKind::Vanilla {
                            None
                        } else {
                            Some(i.loader)
                        },
                    ),
                    (Some(i), _) => (Some(i.mc_version.clone()), None),
                    (None, _) => (None, None),
                }
            } else {
                (None, None)
            };

            let seq = state.catalog_load_seq.fetch_add(1, Ordering::SeqCst) + 1;
            ui.set_discover_banner_text("".into());

            if provider == ProviderKind::CurseForge
                && !state.config.lock().unwrap().is_curseforge_configured()
            {
                ui.set_cf_configured(false);
                ui.set_browser_loading(false);
                ui.set_catalog_items(ModelRc::new(VecModel::from(Vec::<CatalogItemUi>::new())));
                ui.set_status_text("CurseForge isn't enabled in this build yet".into());
                return;
            }

            ui.set_browser_loading(true);
            ui.set_status_text(
                format!("Searching {} ({})...", provider.display_name(), kind_label).into(),
            );
            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);
            let q = SearchQuery {
                query: query_str.to_string(),
                provider,
                kind,
                mc_version: mc_ver.clone(),
                loader,
                limit: 25,
            };

            rt.spawn(async move {
                let cfg = state.config.lock().unwrap().clone();
                match search_catalog(&state.client, &cfg, &q).await {
                    Ok(items) => {
                        if state.catalog_load_seq.load(Ordering::SeqCst) != seq {
                            return;
                        }
                        let count = items.len();
                        let icon_urls: Vec<(usize, String)> = items
                            .iter()
                            .enumerate()
                            .filter_map(|(i, it)| it.icon_url.clone().map(|u| (i, u)))
                            .collect();
                        let ui_c = ui_weak_task.clone();
                        let state_c = Arc::clone(&state);
                        let _ = slint::invoke_from_event_loop(move || {
                            if state_c.catalog_load_seq.load(Ordering::SeqCst) != seq {
                                return;
                            }
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_browser_loading(false);
                                let ui_items: Vec<CatalogItemUi> = items
                                    .into_iter()
                                    .map(|it| CatalogItemUi {
                                        id: it.id.into(),
                                        provider: it.provider.display_name().into(),
                                        title: it.title.into(),
                                        author: it.author.into(),
                                        description: it.description.into(),
                                        downloads: format_downloads(it.downloads).into(),
                                        content_kind: kind_label.clone().into(),
                                        is_modpack: it.kind == ContentKind::Modpack,
                                        has_icon: false,
                                        icon: Image::default(),
                                        install_state: "".into(),
                                    })
                                    .collect();
                                ui.set_catalog_items(ModelRc::new(VecModel::from(ui_items)));
                                if count == 0 && mc_ver.is_some() {
                                    let hint = format!(
                                        "No {} found matching MC {}{}. Try another query or uncheck 'Match MC & Loader'.",
                                        kind_label,
                                        mc_ver.as_deref().unwrap_or(""),
                                        loader
                                            .map(|l| format!(" ({})", l.display_name()))
                                            .unwrap_or_default()
                                    );
                                    ui.set_discover_banner_kind("info".into());
                                    ui.set_discover_banner_text(hint.into());
                                }
                                ui.set_status_text(format!("Found {count} {kind_label} results").into());
                            }
                        });
                        spawn_icon_loader(
                            ui_weak_task,
                            Arc::clone(&state),
                            seq,
                            icon_urls,
                        );
                    }
                    Err(e) => {
                        if state.catalog_load_seq.load(Ordering::SeqCst) != seq {
                            return;
                        }
                        let msg = format!("Search failed: {e}");
                        let state_c = Arc::clone(&state);
                        let _ = slint::invoke_from_event_loop(move || {
                            if state_c.catalog_load_seq.load(Ordering::SeqCst) != seq {
                                return;
                            }
                            if let Some(ui) = ui_weak_task.upgrade() {
                                ui.set_browser_loading(false);
                                ui.set_discover_banner_kind("error".into());
                                ui.set_discover_banner_text(msg.clone().into());
                                ui.set_status_text(msg.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_open_project_detail(move |provider_str, id_str, kind_str, is_modpack| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let provider = ProviderKind::from_label(provider_str.as_str());
            let prov_name = provider.display_name().to_string();
            let pid = id_str.to_string();

            let seq = state.detail_load_seq.fetch_add(1, Ordering::SeqCst) + 1;

            ui.set_show_project_detail(true);
            ui.set_detail_provider(prov_name.clone().into());
            ui.set_detail_id(pid.clone().into());
            ui.set_detail_content_kind(kind_str);
            ui.set_detail_is_modpack(is_modpack);
            ui.set_detail_title("Loading details...".into());
            ui.set_detail_body("".into());
            ui.set_detail_has_icon(false);
            ui.set_detail_icon(Image::default());
            ui.set_detail_gallery(ModelRc::new(VecModel::from(Vec::<GalleryImageUi>::new())));
            ui.set_detail_gallery_index(0);
            sync_reviews_to_ui(&ui, &state, &prov_name, &pid);

            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);
            rt.spawn(async move {
                let cfg = state.config.lock().unwrap().clone();
                match fetch_project_details(&state.client, &cfg, provider, &pid, is_modpack).await {
                    Ok(det) => {
                        if state.detail_load_seq.load(Ordering::SeqCst) != seq {
                            return;
                        }
                        let stats = format!(
                            "by {}  •  {} downloads  •  {}",
                            det.author,
                            format_downloads(det.downloads),
                            det.community_metric_label
                        );
                        let vers = if !det.game_versions.is_empty() || !det.loaders.is_empty() {
                            format!(
                                "MC: {}  |  Loaders: {}",
                                if det.game_versions.is_empty() {
                                    "various".to_string()
                                } else {
                                    det.game_versions.join(", ")
                                },
                                if det.loaders.is_empty() {
                                    "auto".to_string()
                                } else {
                                    det.loaders.join(", ")
                                }
                            )
                        } else {
                            String::new()
                        };
                        let gallery_titles: Vec<String> =
                            det.gallery.iter().map(|g| g.title.clone()).collect();
                        let gallery_urls: Vec<(usize, String)> = det
                            .gallery
                            .iter()
                            .enumerate()
                            .map(|(i, g)| (i, g.url.clone()))
                            .collect();
                        let icon_url = det.icon_url.clone();

                        let ui_set = ui_weak_task.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_set.upgrade() {
                                ui.set_detail_title(det.title.into());
                                ui.set_detail_author(det.author.into());
                                ui.set_detail_stats(stats.into());
                                ui.set_detail_versions(vers.into());
                                ui.set_detail_body(det.body.into());
                                ui.set_detail_webpage_url(det.webpage_url.into());
                                ui.set_detail_gallery_index(0);
                                let slots: Vec<GalleryImageUi> = gallery_titles
                                    .into_iter()
                                    .map(|title| GalleryImageUi {
                                        title: title.into(),
                                        loaded: false,
                                        img: Image::default(),
                                    })
                                    .collect();
                                ui.set_detail_gallery(ModelRc::new(VecModel::from(slots)));
                            }
                        });

                        spawn_detail_media_loader(
                            ui_weak_task.clone(),
                            Arc::clone(&state),
                            seq,
                            icon_url,
                            gallery_urls,
                        );
                    }
                    Err(e) => {
                        let msg = format!("Could not load details: {e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak_task.upgrade() {
                                ui.set_detail_title("Details unavailable".into());
                                ui.set_detail_body(msg.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_submit_review(move |provider_str, id_str, rating, comment| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let trimmed = comment.trim();
            if trimmed.is_empty() {
                ui.set_status_text("Write a short comment before posting your review".into());
                return;
            }
            let author = state
                .accounts
                .lock()
                .unwrap()
                .active()
                .map(|a| a.username.clone())
                .unwrap_or_else(|| "Player".to_string());
            {
                let mut store = state.reviews.lock().unwrap();
                store.add_review(
                    provider_str.to_string(),
                    id_str.to_string(),
                    author,
                    rating.clamp(1, 5) as u8,
                    trimmed.to_string(),
                );
                let _ = store.save(&state.paths);
            }
            ui.set_draft_review_comment("".into());
            sync_reviews_to_ui(&ui, &state, provider_str.as_str(), id_str.as_str());
            ui.set_status_text("Review posted!".into());
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_install_catalog_item(move |provider_str, id_str, kind_str, is_modpack| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let provider = ProviderKind::from_label(provider_str.as_str());
            let kind = ContentKind::from_label(kind_str.as_str());
            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);
            let project_id = id_str.to_string();
            let prov_display = provider.display_name().to_string();

            if is_modpack {
                set_catalog_item_state(&ui, &prov_display, &project_id, "adding");
                ui.set_progress_visible(true);
                ui.set_progress_value(0.0);
                let msg = format!("Installing {} modpack...", provider.display_name());
                ui.set_discover_banner_kind("info".into());
                ui.set_discover_banner_text(msg.clone().into());
                ui.set_status_text(msg.into());
                rt.spawn(async move {
                    let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<ProgressEvent>();
                    let ui_prog = ui_weak_task.clone();
                    tokio::spawn(async move {
                        while let Some(ev) = prog_rx.recv().await {
                            let frac = if ev.total > 0 { ev.current as f32 / ev.total as f32 } else { 0.0 };
                            let txt = format!("{}: {}/{} ({})", ev.stage, ev.current, ev.total, ev.message);
                            let ui_c = ui_prog.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_c.upgrade() {
                                    ui.set_progress_value(frac);
                                    ui.set_status_text(txt.into());
                                }
                            });
                        }
                    });

                    let cfg = state.config.lock().unwrap().clone();
                    let res = install_modpack_from_provider(
                        &state.client,
                        &cfg,
                        &state.paths,
                        provider,
                        &project_id,
                        Some(&prog_tx),
                    )
                    .await;

                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak_task.upgrade() {
                            ui.set_progress_visible(false);
                            match res {
                                Ok(out) => {
                                    set_catalog_item_state(&ui, &prov_display, &project_id, "added");
                                    if let Ok(list) = InstanceManager::new(state.paths.clone()).list() {
                                        *state.instances.lock().unwrap() = list;
                                    }
                                    sync_instances_to_ui(&ui, &state);
                                    if !out.blocked_mods.is_empty() {
                                        let bms: Vec<BlockedModUi> = out
                                            .blocked_mods
                                            .into_iter()
                                            .map(|b| BlockedModUi {
                                                name: b.name.into(),
                                                url: b.url.into(),
                                            })
                                            .collect();
                                        ui.set_blocked_mods(ModelRc::new(VecModel::from(bms)));
                                    }
                                    ui.set_discover_banner_text("".into());
                                    ui.set_active_tab(0);
                                    ui.set_status_text(
                                        format!("Installed modpack '{}'!", out.instance.name).into(),
                                    );
                                }
                                Err(e) => {
                                    set_catalog_item_state(&ui, &prov_display, &project_id, "");
                                    let msg = format!("Modpack install failed: {e}");
                                    ui.set_discover_banner_kind("error".into());
                                    ui.set_discover_banner_text(msg.clone().into());
                                    ui.set_status_text(msg.into());
                                }
                            }
                        }
                    });
                });
            } else {
                let Some(inst) = selected_instance(&ui, &state) else {
                    let msg = "Create or select a target instance first to install mods/packs!";
                    ui.set_discover_banner_kind("error".into());
                    ui.set_discover_banner_text(msg.into());
                    ui.set_status_text(msg.into());
                    return;
                };
                set_catalog_item_state(&ui, &prov_display, &project_id, "adding");
                let msg = format!("Downloading {} into '{}'...", kind.label(), inst.name);
                ui.set_discover_banner_kind("info".into());
                ui.set_discover_banner_text(msg.clone().into());
                ui.set_status_text(msg.into());
                rt.spawn(async move {
                    let cfg = state.config.lock().unwrap().clone();
                    let res = install_content_from_provider(
                        &state.client,
                        &cfg,
                        &state.paths,
                        provider,
                        &inst,
                        &project_id,
                        kind,
                    )
                    .await;
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak_task.upgrade() {
                            match res {
                                Ok(fname) => {
                                    set_catalog_item_state(&ui, &prov_display, &project_id, "added");
                                    let folder = match kind {
                                        ContentKind::ResourcePack => ContentFolder::ResourcePacks,
                                        ContentKind::ShaderPack => ContentFolder::ShaderPacks,
                                        _ => ContentFolder::Mods,
                                    };
                                    sync_content_to_ui(&ui, &state, folder);
                                    let ok_msg = format!("Added {fname} to '{}'", inst.name);
                                    ui.set_discover_banner_kind("success".into());
                                    ui.set_discover_banner_text(ok_msg.clone().into());
                                    ui.set_status_text(ok_msg.into());
                                }
                                Err(e) => {
                                    set_catalog_item_state(&ui, &prov_display, &project_id, "");
                                    let err_msg = format!("Could not add {}: {e}", kind.label());
                                    ui.set_discover_banner_kind("error".into());
                                    ui.set_discover_banner_text(err_msg.clone().into());
                                    ui.set_status_text(err_msg.into());
                                }
                            }
                        }
                    });
                });
            }
        });
    }

    // === Accounts callbacks ===
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_add_offline_account(move |username| {
            if let Some(ui) = ui_weak.upgrade() {
                let trimmed = username.trim();
                if trimmed.is_empty() {
                    ui.set_status_text("Enter a username first".into());
                    return;
                }
                let acc = Account::offline(trimmed);
                let mut store = state.accounts.lock().unwrap();
                store.add_or_update(acc);
                let _ = store.save(&state.paths);
                drop(store);
                ui.set_offline_username("".into());
                sync_accounts_to_ui(&ui, &state);
                ui.set_status_text(format!("Added offline account '{trimmed}'").into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_start_ms_login(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let Some(client_id) = state.config.lock().unwrap().effective_ms_client_id() else {
                ui.set_ms_auth_status(
                    "Local dev build has no Microsoft Client ID baked in yet. Set REDLAUNCH_MS_CLIENT_ID in GitHub Secrets for release builds (or override in Settings -> Advanced).".into(),
                );
                return;
            };
            ui.set_ms_auth_status("Starting Microsoft sign-in...".into());
            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);

            rt.spawn(async move {
                let ui_open = ui_weak_task.clone();
                let res = sign_in_microsoft_browser(&state.client, &client_id, move |auth_url| {
                    let _ = open::that(&auth_url);
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_open.upgrade() {
                            ui.set_ms_device_code("".into());
                            ui.set_ms_verification_url(auth_url.into());
                            ui.set_ms_auth_status(
                                "Browser opened! Complete Microsoft sign-in in your browser — no code needed.".into(),
                            );
                        }
                    });
                })
                .await;

                match res {
                    Ok(account) => {
                        let name = account.username.clone();
                        {
                            let mut store = state.accounts.lock().unwrap();
                            store.add_or_update(account);
                            let _ = store.save(&state.paths);
                        }
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak_task.upgrade() {
                                ui.set_ms_device_code("".into());
                                ui.set_ms_verification_url("".into());
                                ui.set_ms_auth_status(format!("Signed in as {name}!").into());
                                sync_accounts_to_ui(&ui, &state);
                            }
                        });
                    }
                    Err(e) => {
                        let msg = format!("Microsoft sign-in failed: {e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak_task.upgrade() {
                                ui.set_ms_device_code("".into());
                                ui.set_ms_verification_url("".into());
                                ui.set_ms_auth_status(msg.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        ui.on_open_url(move |url| {
            let _ = open::that(url.as_str());
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_copy_text(move |text| {
            let ok = arboard::Clipboard::new()
                .and_then(|mut cb| cb.set_text(text.to_string()))
                .is_ok();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status_text(
                    if ok {
                        "Copied to clipboard!"
                    } else {
                        "Could not access system clipboard."
                    }
                    .into(),
                );
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_set_active_account(move |id| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut store = state.accounts.lock().unwrap();
                store.active_id = Some(id.to_string());
                let _ = store.save(&state.paths);
                drop(store);
                sync_accounts_to_ui(&ui, &state);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_remove_account(move |id| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut store = state.accounts.lock().unwrap();
                store.remove(id.as_str());
                let _ = store.save(&state.paths);
                drop(store);
                sync_accounts_to_ui(&ui, &state);
            }
        });
    }

    // === Console & Settings callbacks ===
    {
        let ui_weak = ui.as_weak();
        ui.on_clear_console(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_console_log("".into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let rt = Arc::clone(&rt);
        ui.on_rescan_java(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status_text("Scanning Java runtimes...".into());
                let ui_c = ui.as_weak();
                rt.spawn_blocking(move || {
                    let javas = detect_java_installations();
                    let count = javas.len();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_c.upgrade() {
                            let items: Vec<JavaItemUi> = javas
                                .into_iter()
                                .map(|j| JavaItemUi {
                                    label: j.display_label().into(),
                                    path: j.path.to_string_lossy().to_string().into(),
                                })
                                .collect();
                            ui.set_detected_javas(ModelRc::new(VecModel::from(items)));
                            ui.set_status_text(format!("Found {count} Java runtime(s)").into());
                        }
                    });
                });
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_select_detected_java(move |path| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_cfg_java_path(path);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_save_settings(move |java_path, min_ram, max_ram, jvm_args, ms_cid, cf_key, cf_proxy| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut cfg = state.config.lock().unwrap();
                cfg.default_java_path = if java_path.trim().is_empty() {
                    None
                } else {
                    Some(java_path.trim().to_string())
                };
                cfg.default_min_memory_mb = min_ram.max(512) as u32;
                cfg.default_max_memory_mb = max_ram.max(min_ram).max(1024) as u32;
                cfg.default_jvm_args = jvm_args.to_string();
                cfg.microsoft_client_id = ms_cid.trim().to_string();
                cfg.curseforge_api_key = cf_key.trim().to_string();
                cfg.curseforge_proxy_url = cf_proxy.trim().to_string();
                ui.set_cf_configured(cfg.is_curseforge_configured());
                match cfg.save(&state.paths) {
                    Ok(()) => ui.set_status_text("Settings saved".into()),
                    Err(e) => ui.set_status_text(format!("Failed to save settings: {e}").into()),
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_save_appearance(
            move |theme_id,
                  accent_id,
                  compact_cards,
                  sidebar_mode,
                  corner_style,
                  show_welcome,
                  show_console,
                  close_on_launch| {
                let mut cfg = state.config.lock().unwrap();
                cfg.theme_id = theme_id.to_string();
                cfg.accent_id = accent_id.to_string();
                cfg.compact_cards = compact_cards;
                cfg.sidebar_mode = sidebar_mode.to_string();
                cfg.corner_style = corner_style.to_string();
                cfg.show_welcome_banner = show_welcome;
                cfg.show_console_on_launch = show_console;
                cfg.close_launcher_on_game_start = close_on_launch;
                let res = cfg.save(&state.paths);
                drop(cfg);
                if let Some(ui) = ui_weak.upgrade() {
                    match res {
                        Ok(()) => ui.set_status_text("Appearance & preferences saved".into()),
                        Err(e) => {
                            ui.set_status_text(format!("Failed to save appearance: {e}").into())
                        }
                    }
                }
            },
        );
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_toggle_auto_updates(move |enabled| {
            let mut cfg = state.config.lock().unwrap();
            cfg.auto_check_updates = enabled;
            let _ = cfg.save(&state.paths);
            drop(cfg);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status_text(
                    if enabled {
                        "Automatic startup update checks enabled"
                    } else {
                        "Automatic startup update checks disabled"
                    }
                    .into(),
                );
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_check_for_updates(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            ui.set_update_checking(true);
            ui.set_update_status_text("Checking GitHub Releases for updates...".into());
            let ui_c = ui.as_weak();
            let state = Arc::clone(&state);

            rt.spawn(async move {
                match check_for_updates(&state.client).await {
                    Ok(info) => {
                        *state.latest_update.lock().unwrap() = Some(info.clone());
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_update_checking(false);
                                apply_update_info_to_ui(&ui, &info);
                                ui.set_status_text(
                                    if info.update_available {
                                        format!("Update v{} is available!", info.latest_version)
                                    } else {
                                        format!("RedLaunch v{} is up to date", info.current_version)
                                    }
                                    .into(),
                                );
                            }
                        });
                    }
                    Err(e) => {
                        let msg = format!("Update check failed: {e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_update_checking(false);
                                ui.set_update_status_text(msg.clone().into());
                                ui.set_status_text(msg.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_download_and_install_update(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let Some(info) = state.latest_update.lock().unwrap().clone() else {
                ui.set_update_status_text("Run 'Check for Updates' first.".into());
                return;
            };
            ui.set_update_downloading(true);
            ui.set_progress_visible(true);
            ui.set_progress_value(0.0);
            ui.set_update_status_text("Downloading update & verifying SHA-256...".into());

            let ui_c = ui.as_weak();
            let state = Arc::clone(&state);
            rt.spawn(async move {
                let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<ProgressEvent>();
                let ui_prog = ui_c.clone();
                tokio::spawn(async move {
                    while let Some(ev) = prog_rx.recv().await {
                        let ratio = if ev.total > 0 {
                            (ev.current as f32 / ev.total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let msg = ev.message;
                        let ui_p = ui_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_p.upgrade() {
                                ui.set_progress_visible(true);
                                ui.set_progress_value(ratio);
                                ui.set_status_text(msg.into());
                            }
                        });
                    }
                });

                match download_update(&state.client, &state.paths, &info, Some(&prog_tx)).await {
                    Ok(downloaded_path) => {
                        let launch_res = launch_downloaded_installer(&downloaded_path);
                        let file_display = downloaded_path
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| downloaded_path.display().to_string());
                        let is_win_setup = cfg!(windows)
                            && file_display.to_ascii_lowercase().ends_with("-setup.exe");

                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_update_downloading(false);
                                ui.set_progress_visible(false);
                                match launch_res {
                                    Ok(()) => {
                                        ui.set_update_status_text(
                                            format!("Verified & launched {file_display}! Follow the installer to finish updating.").into(),
                                        );
                                        ui.set_status_text(format!("Launched update {file_display}").into());
                                        if is_win_setup {
                                            let _ = slint::quit_event_loop();
                                        }
                                    }
                                    Err(e) => {
                                        let msg = format!("Downloaded to {}, but could not open: {e}", downloaded_path.display());
                                        ui.set_update_status_text(msg.clone().into());
                                        ui.set_status_text(msg.into());
                                    }
                                }
                            }
                        });
                    }
                    Err(e) => {
                        let msg = format!("Update download failed: {e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_update_downloading(false);
                                ui.set_progress_visible(false);
                                ui.set_update_status_text(msg.clone().into());
                                ui.set_status_text(msg.into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let state = Arc::clone(&state);
        ui.on_open_data_folder(move || {
            let _ = open::that(state.paths.root());
        });
    }

    ui.run()?;
    Ok(())
}

fn sync_mc_versions_to_ui(ui: &MainWindow, state: &AppState) {
    let Some(manifest) = state.manifest.lock().unwrap().clone() else {
        return;
    };
    let show_rel = ui.get_include_releases();
    let show_snap = ui.get_include_snapshots();
    let show_beta = ui.get_include_betas();
    let show_alpha = ui.get_include_alphas();
    let oldest_first = ui.get_versions_oldest_first();
    let query = ui.get_mc_version_filter().trim().to_ascii_lowercase();

    let mut vers: Vec<McVersionUi> = manifest
        .versions
        .iter()
        .filter(|v| {
            let type_ok = match v.version_type.as_str() {
                "release" => show_rel,
                "snapshot" => show_snap,
                "old_beta" => show_beta,
                "old_alpha" => show_alpha,
                _ => show_snap,
            };
            type_ok && (query.is_empty() || v.id.to_ascii_lowercase().contains(&query))
        })
        .map(|v| {
            let (kind_label, is_legacy) = match v.version_type.as_str() {
                "release" => ("Release", false),
                "snapshot" => ("Snapshot", false),
                "old_beta" => ("Beta", true),
                "old_alpha" => ("Alpha", true),
                _ => ("Snapshot", false),
            };
            let date = v
                .release_time
                .split('T')
                .next()
                .unwrap_or("")
                .to_string();
            McVersionUi {
                id: v.id.clone().into(),
                kind_label: kind_label.into(),
                release_date: date.into(),
                is_legacy,
            }
        })
        .collect();

    if oldest_first {
        vers.reverse();
    }

    let count = vers.len() as i32;
    let current = ui.get_new_inst_mc_version();
    let keep_current = !current.is_empty() && vers.iter().any(|v| v.id == current);
    if !keep_current {
        if let Some(first) = vers.first() {
            ui.set_new_inst_mc_version(first.id.clone());
            if first.is_legacy {
                ui.set_new_inst_loader("Vanilla".into());
            }
        } else {
            ui.set_new_inst_mc_version("".into());
        }
    }
    ui.set_mc_version_count(count);
    ui.set_mc_versions(ModelRc::new(VecModel::from(vers)));
}

fn selected_instance(ui: &MainWindow, state: &AppState) -> Option<InstanceConfig> {
    let idx = ui.get_selected_instance_index();
    if idx < 0 {
        return None;
    }
    state.filtered_instances.lock().unwrap().get(idx as usize).cloned()
}

fn sync_instances_to_ui(ui: &MainWindow, state: &AppState) {
    let filter = ui.get_instance_filter().trim().to_ascii_lowercase();
    let list = state.instances.lock().unwrap();
    let filtered: Vec<InstanceConfig> = list
        .iter()
        .filter(|i| {
            filter.is_empty()
                || i.name.to_ascii_lowercase().contains(&filter)
                || i.group.to_ascii_lowercase().contains(&filter)
                || i.mc_version.to_ascii_lowercase().contains(&filter)
                || i.loader.display_name().to_ascii_lowercase().contains(&filter)
        })
        .cloned()
        .collect();
    let ui_list: Vec<InstanceItem> = filtered
        .iter()
        .map(|i| {
            let icon_path = state.paths.instance_dir(&i.id).join("icon.png");
            let (has_icon, icon) = match load_local_icon(&icon_path) {
                Some(img) => (true, img),
                None => (false, Image::default()),
            };
            InstanceItem {
                id: i.id.clone().into(),
                name: i.name.clone().into(),
                group: i.group.clone().into(),
                mc_version: i.mc_version.clone().into(),
                loader: i.loader.display_name().into(),
                loader_version: i.loader_version.clone().unwrap_or_default().into(),
                has_icon,
                icon,
            }
        })
        .collect();
    *state.filtered_instances.lock().unwrap() = filtered;
    let len = ui_list.len() as i32;
    ui.set_instances(ModelRc::new(VecModel::from(ui_list)));
    if len > 0 && ui.get_selected_instance_index() < 0 {
        ui.set_selected_instance_index(0);
    } else if ui.get_selected_instance_index() >= len {
        ui.set_selected_instance_index(len - 1);
    }
}

fn sync_accounts_to_ui(ui: &MainWindow, state: &AppState) {
    let store = state.accounts.lock().unwrap();
    let active_id = store.active_id.as_deref();
    let label = match store.active() {
        Some(a) => format!(
            "{} ({})",
            a.username,
            match a.kind {
                AccountKind::Microsoft => "Microsoft",
                AccountKind::Offline => "Offline",
            }
        ),
        None => "No account".to_string(),
    };
    let items: Vec<AccountItem> = store
        .accounts
        .iter()
        .map(|a| AccountItem {
            id: a.id.clone().into(),
            username: a.username.clone().into(),
            kind: match a.kind {
                AccountKind::Microsoft => "Microsoft".into(),
                AccountKind::Offline => "Offline".into(),
            },
            active: Some(a.id.as_str()) == active_id,
        })
        .collect();
    let active_user = store
        .active()
        .map(|a| a.username.clone())
        .unwrap_or_default();
    ui.set_active_account_label(label.into());
    ui.set_active_username(active_user.into());
    ui.set_accounts(ModelRc::new(VecModel::from(items)));
}

fn sync_settings_to_ui(ui: &MainWindow, state: &AppState) {
    let cfg = state.config.lock().unwrap();
    ui.set_cfg_java_path(cfg.default_java_path.clone().unwrap_or_default().into());
    ui.set_cfg_min_ram(cfg.default_min_memory_mb as i32);
    ui.set_cfg_max_ram(cfg.default_max_memory_mb as i32);
    ui.set_cfg_jvm_args(cfg.default_jvm_args.clone().into());
    ui.set_cfg_show_console_on_launch(cfg.show_console_on_launch);
    ui.set_cfg_close_on_launch(cfg.close_launcher_on_game_start);
    ui.set_cfg_auto_check_updates(cfg.auto_check_updates);
    ui.set_cfg_ms_client_id(cfg.microsoft_client_id.clone().into());
    ui.set_cfg_cf_api_key(cfg.curseforge_api_key.clone().into());
    ui.set_cfg_cf_proxy_url(cfg.curseforge_proxy_url.clone().into());
    ui.set_cf_configured(cfg.is_curseforge_configured());

    let theme = ui.global::<Theme>();
    theme.set_theme_id(cfg.theme_id.clone().into());
    theme.set_accent_id(cfg.accent_id.clone().into());
    theme.set_compact_cards(cfg.compact_cards);
    theme.set_sidebar_mode(cfg.sidebar_mode.clone().into());
    theme.set_corner_style(cfg.corner_style.clone().into());
    theme.set_show_welcome_banner(cfg.show_welcome_banner);
}

fn sync_export_archives_to_ui(ui: &MainWindow, state: &AppState) {
    let mgr = InstanceManager::new(state.paths.clone());
    let items: Vec<ExportArchiveUi> = mgr
        .list_exported_archives()
        .into_iter()
        .map(|p| {
            let file_name = p
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string());
            let size_bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            let size_label = if size_bytes >= 1024 * 1024 {
                format!("{:.1} MB", size_bytes as f64 / (1024.0 * 1024.0))
            } else {
                format!("{:.0} KB", (size_bytes as f64 / 1024.0).max(1.0))
            };
            ExportArchiveUi {
                file_name: file_name.into(),
                full_path: p.to_string_lossy().to_string().into(),
                size_label: size_label.into(),
            }
        })
        .collect();
    ui.set_export_archives(ModelRc::new(VecModel::from(items)));
}

fn set_catalog_item_state(ui: &MainWindow, provider: &str, id: &str, new_state: &str) {
    let model = ui.get_catalog_items();
    for idx in 0..model.row_count() {
        if let Some(mut item) = model.row_data(idx) {
            if item.id.as_str() == id && item.provider.as_str() == provider {
                item.install_state = new_state.into();
                model.set_row_data(idx, item);
                break;
            }
        }
    }
}

fn sync_content_to_ui(ui: &MainWindow, state: &AppState, folder: ContentFolder) {
    let Some(inst) = selected_instance(ui, state) else { return };
    let mgr = InstanceManager::new(state.paths.clone());
    if let Ok(items) = mgr.list_content(&inst.id, folder) {
        let ui_items: Vec<ModItem> = items
            .into_iter()
            .map(|m| ModItem {
                file_name: m.file_name.into(),
                enabled: m.enabled,
                size_label: if m.is_dir && folder == ContentFolder::Worlds {
                    "World".into()
                } else {
                    format!("{:.1} KB", m.size_bytes as f64 / 1024.0).into()
                },
            })
            .collect();
        ui.set_installed_mods(ModelRc::new(VecModel::from(ui_items)));
    }
}

fn sync_reviews_to_ui(ui: &MainWindow, state: &AppState, provider: &str, project_id: &str) {
    let store = state.reviews.lock().unwrap();
    let list = store.list_for(provider, project_id);
    let avg_label = match store.average_rating(provider, project_id) {
        Some((avg, count)) => format!("★ {avg:.1} / 5 ({count})"),
        None => "No user reviews yet".to_string(),
    };
    let ui_revs: Vec<ReviewItemUi> = list
        .into_iter()
        .map(|r| {
            let filled = "★".repeat(r.rating as usize);
            let empty = "☆".repeat(5usize.saturating_sub(r.rating as usize));
            ReviewItemUi {
                id: r.id.into(),
                author: r.author.into(),
                stars_text: format!("{filled}{empty}").into(),
                rating: r.rating as i32,
                comment: r.comment.into(),
                date_label: r.created_at.format("%Y-%m-%d").to_string().into(),
            }
        })
        .collect();
    ui.set_detail_avg_rating(avg_label.into());
    ui.set_detail_reviews(ModelRc::new(VecModel::from(ui_revs)));
}

fn apply_update_info_to_ui(ui: &MainWindow, info: &UpdateInfo) {
    ui.set_update_available(info.update_available);
    ui.set_update_latest_version(info.latest_version.clone().into());
    ui.set_update_release_url(info.release_url.clone().into());
    ui.set_update_notes(info.release_notes.clone().into());
    ui.set_update_asset_label(info.asset_name.clone().unwrap_or_default().into());
    if info.update_available {
        ui.set_update_status_text(
            format!(
                "RedLaunch v{} is available (you have v{}). Download verifies SHA-256 automatically.",
                info.latest_version, info.current_version
            )
            .into(),
        );
    } else {
        ui.set_update_status_text(
            format!(
                "You're up to date! Running the latest release (v{}).",
                info.current_version
            )
            .into(),
        );
    }
}

fn launch_downloaded_installer(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        if lower.ends_with(".exe") {
            std::process::Command::new(path).spawn()?;
            return Ok(());
        }
    }
    open::that(path)
}

fn format_downloads(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn load_local_icon(path: &Path) -> Option<Image> {
    if !path.exists() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    decode_slint_icon(&bytes)
}

fn decode_slint_icon(bytes: &[u8]) -> Option<Image> {
    let img = image::load_from_memory(bytes).ok()?;
    let resized = img.thumbnail(64, 64).to_rgba8();
    let (w, h) = resized.dimensions();
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(resized.as_raw(), w, h);
    Some(Image::from_rgba8(buf))
}

fn spawn_detail_media_loader(
    ui_weak: slint::Weak<MainWindow>,
    state: Arc<AppState>,
    seq: u64,
    icon_url: Option<String>,
    gallery_urls: Vec<(usize, String)>,
) {
    // 1. Project icon
    if let Some(url) = icon_url {
        let ui_c = ui_weak.clone();
        let state_c = Arc::clone(&state);
        tokio::spawn(async move {
            let Some(bytes) = fetch_cached_media(&state_c.client, &state_c.paths.icons_cache, "icon", &url).await else {
                return;
            };
            let decoded = tokio::task::spawn_blocking(move || {
                let img = image::load_from_memory(&bytes).ok()?;
                let resized = img.thumbnail(96, 96).to_rgba8();
                let (w, h) = resized.dimensions();
                Some((resized.into_raw(), w, h))
            })
            .await
            .ok()
            .flatten();

            if let Some((raw, w, h)) = decoded {
                if state_c.detail_load_seq.load(Ordering::SeqCst) != seq {
                    return;
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if state_c.detail_load_seq.load(Ordering::SeqCst) != seq {
                        return;
                    }
                    if let Some(ui) = ui_c.upgrade() {
                        let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&raw, w, h);
                        ui.set_detail_icon(Image::from_rgba8(buf));
                        ui.set_detail_has_icon(true);
                    }
                });
            }
        });
    }

    // 2. Gallery screenshots (up to 720x420 crisp preview, cached on disk)
    for (idx, url) in gallery_urls {
        let ui_c = ui_weak.clone();
        let state_c = Arc::clone(&state);
        tokio::spawn(async move {
            let Some(bytes) = fetch_cached_media(&state_c.client, &state_c.paths.icons_cache, "gallery", &url).await else {
                return;
            };
            let decoded = tokio::task::spawn_blocking(move || {
                let img = image::load_from_memory(&bytes).ok()?;
                let resized = img.thumbnail(720, 420).to_rgba8();
                let (w, h) = resized.dimensions();
                Some((resized.into_raw(), w, h))
            })
            .await
            .ok()
            .flatten();

            if let Some((raw, w, h)) = decoded {
                if state_c.detail_load_seq.load(Ordering::SeqCst) != seq {
                    return;
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if state_c.detail_load_seq.load(Ordering::SeqCst) != seq {
                        return;
                    }
                    if let Some(ui) = ui_c.upgrade() {
                        let model = ui.get_detail_gallery();
                        if let Some(mut slot) = model.row_data(idx) {
                            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&raw, w, h);
                            slot.img = Image::from_rgba8(buf);
                            slot.loaded = true;
                            model.set_row_data(idx, slot);
                        }
                    }
                });
            }
        });
    }
}

async fn fetch_cached_media(
    client: &Client,
    cache_dir: &Path,
    prefix: &str,
    url: &str,
) -> Option<Vec<u8>> {
    let hash = hex::encode(Sha1::digest(url.as_bytes()));
    let cache_path = cache_dir.join(format!("{prefix}_{hash}.img"));
    if let Ok(b) = std::fs::read(&cache_path) {
        return Some(b);
    }
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?.to_vec();
    let _ = std::fs::write(&cache_path, &bytes);
    Some(bytes)
}

fn spawn_icon_loader(
    ui_weak: slint::Weak<MainWindow>,
    state: Arc<AppState>,
    seq: u64,
    icon_urls: Vec<(usize, String)>,
) {
    for (idx, url) in icon_urls {
        let ui_c = ui_weak.clone();
        let state_c = Arc::clone(&state);
        tokio::spawn(async move {
            let hash = hex::encode(Sha1::digest(url.as_bytes()));
            let cache_path = state_c.paths.icons_cache.join(format!("{hash}.img"));
            let bytes = if let Ok(b) = std::fs::read(&cache_path) {
                b
            } else {
                match state_c.client.get(&url).send().await {
                    Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                        Ok(b) => {
                            let v = b.to_vec();
                            let _ = std::fs::write(&cache_path, &v);
                            v
                        }
                        Err(_) => return,
                    },
                    _ => return,
                }
            };

            if state_c.catalog_load_seq.load(Ordering::SeqCst) != seq {
                return;
            }

            let decoded = tokio::task::spawn_blocking(move || {
                let img = image::load_from_memory(&bytes).ok()?;
                let resized = img.thumbnail(64, 64).to_rgba8();
                let (w, h) = resized.dimensions();
                Some((resized.into_raw(), w, h))
            })
            .await
            .ok()
            .flatten();

            if let Some((raw, w, h)) = decoded {
                let _ = slint::invoke_from_event_loop(move || {
                    if state_c.catalog_load_seq.load(Ordering::SeqCst) != seq {
                        return;
                    }
                    if let Some(ui) = ui_c.upgrade() {
                        let model = ui.get_catalog_items();
                        if let Some(mut item) = model.row_data(idx) {
                            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&raw, w, h);
                            item.icon = Image::from_rgba8(buf);
                            item.has_icon = true;
                            model.set_row_data(idx, item);
                        }
                    }
                });
            }
        });
    }
}
