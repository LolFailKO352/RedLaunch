slint::include_modules!();

use launcher_core::accounts::{
    complete_microsoft_device_code, refresh_microsoft_account, start_microsoft_device_code,
    Account, AccountKind, AccountStore,
};
use launcher_core::config::LauncherConfig;
use launcher_core::instances::{InstanceConfig, InstanceManager, ModLoaderKind};
use launcher_core::java::detect_java_installations;
use launcher_core::minecraft::download::ProgressEvent;
use launcher_core::minecraft::launch::prepare_and_launch;
use launcher_core::minecraft::manifest::VersionManifest;
use launcher_core::providers::{modrinth, search_catalog, ContentKind, ProviderKind, SearchQuery};
use launcher_core::LauncherPaths;
use reqwest::Client;
use slint::{ModelRc, SharedString, VecModel};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

struct AppState {
    paths: LauncherPaths,
    config: Mutex<LauncherConfig>,
    accounts: Mutex<AccountStore>,
    instances: Mutex<Vec<InstanceConfig>>,
    filtered_instances: Mutex<Vec<InstanceConfig>>,
    manifest: Mutex<Option<VersionManifest>>,
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    client: Client,
}

impl AppState {
    fn new() -> anyhow::Result<Self> {
        let paths = LauncherPaths::detect()?;
        let config = LauncherConfig::load(&paths)?;
        let accounts = AccountStore::load(&paths)?;
        let inst_mgr = InstanceManager::new(paths.clone());
        let instances = inst_mgr.list()?;
        let client = Client::builder()
            .user_agent("MinecraftRustLauncher/0.1.0")
            .build()?;

        Ok(Self {
            paths,
            config: Mutex::new(config),
            accounts: Mutex::new(accounts),
            filtered_instances: Mutex::new(instances.clone()),
            instances: Mutex::new(instances),
            manifest: Mutex::new(None),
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

    // Populate initial UI state instantaneously (non-blocking)
    sync_instances_to_ui(&ui, &state);
    sync_accounts_to_ui(&ui, &state);
    sync_settings_to_ui(&ui, &state);

    // Async background Java scan so window opens in <50ms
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

    // Background fetch of Mojang version manifest
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        rt.spawn(async move {
            match VersionManifest::fetch(&state.client, &state.paths).await {
                Ok(manifest) => {
                    let releases: Vec<SharedString> = manifest
                        .releases()
                        .into_iter()
                        .take(40)
                        .map(|v| SharedString::from(v.id.as_str()))
                        .collect();
                    let latest = manifest.latest.release.clone();
                    *state.manifest.lock().unwrap() = Some(manifest);
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_mc_versions(ModelRc::new(VecModel::from(releases)));
                            ui.set_new_inst_mc_version(latest.into());
                            ui.set_status_text("Loaded Mojang version manifest".into());
                        }
                    });
                }
                Err(e) => {
                    let msg = format!("Offline / manifest fetch failed: {e}");
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_status_text(msg.into());
                        }
                    });
                }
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
        ui.on_toggle_snapshots(move |show_snaps| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(manifest) = state.manifest.lock().unwrap().as_ref() {
                    let vers: Vec<SharedString> = manifest
                        .versions
                        .iter()
                        .filter(|v| show_snaps || v.version_type == "release")
                        .take(80)
                        .map(|v| SharedString::from(v.id.as_str()))
                        .collect();
                    if let Some(first) = vers.first().cloned() {
                        ui.set_new_inst_mc_version(first);
                    }
                    ui.set_mc_versions(ModelRc::new(VecModel::from(vers)));
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_create_instance(move |name, group, mc_ver, loader_str| {
            if let Some(ui) = ui_weak.upgrade() {
                let mgr = InstanceManager::new(state.paths.clone());
                let loader = ModLoaderKind::from_label(loader_str.as_str());
                match mgr.create(
                    name.to_string(),
                    group.to_string(),
                    mc_ver.to_string(),
                    loader,
                    None,
                ) {
                    Ok(inst) => {
                        if let Ok(list) = mgr.list() {
                            *state.instances.lock().unwrap() = list;
                        }
                        sync_instances_to_ui(&ui, &state);
                        ui.set_new_inst_name("".into());
                        ui.set_show_new_instance(false);
                        ui.set_status_text(format!("Created instance '{}'", inst.name).into());
                    }
                    Err(e) => {
                        ui.set_status_text(format!("Error: {e}").into());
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
                let inst = selected_instance(&ui, &state);
                if let Some(inst) = inst {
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
        ui.on_delete_selected(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let inst = selected_instance(&ui, &state);
                if let Some(inst) = inst {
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

    // === Mods manager callbacks ===
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_load_mods_for_selected(move || {
            if let Some(ui) = ui_weak.upgrade() {
                sync_mods_to_ui(&ui, &state);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_toggle_mod(move |file_name| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let mgr = InstanceManager::new(state.paths.clone());
                    if let Err(e) = mgr.toggle_mod(&inst.id, file_name.as_str()) {
                        ui.set_status_text(format!("Mod toggle failed: {e}").into());
                    }
                    sync_mods_to_ui(&ui, &state);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        ui.on_delete_mod(move |file_name| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(inst) = selected_instance(&ui, &state) {
                    let mgr = InstanceManager::new(state.paths.clone());
                    if let Err(e) = mgr.delete_mod(&inst.id, file_name.as_str()) {
                        ui.set_status_text(format!("Mod delete failed: {e}").into());
                    }
                    sync_mods_to_ui(&ui, &state);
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
                ui.set_status_text("No account selected! Add an account in the Accounts tab.".into());
                ui.set_active_tab(2);
                return;
            };

            ui.set_game_running(true);
            ui.set_progress_visible(true);
            ui.set_progress_value(0.0);
            ui.set_status_text(format!("Preparing {}...", inst.name).into());

            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);
            rt.spawn(async move {
                // Refresh MS token if expired
                if account.kind == AccountKind::Microsoft && account.is_expired() {
                    let cid = state.config.lock().unwrap().microsoft_client_id.clone();
                    if let Ok(refreshed) =
                        refresh_microsoft_account(&state.client, &cid, &account).await
                    {
                        let mut store = state.accounts.lock().unwrap();
                        store.add_or_update(refreshed.clone());
                        let _ = store.save(&state.paths);
                        account = refreshed;
                    }
                }

                let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<ProgressEvent>();
                let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();

                let ui_prog = ui_weak_task.clone();
                tokio::spawn(async move {
                    while let Some(ev) = prog_rx.recv().await {
                        let frac = if ev.total > 0 {
                            ev.current as f32 / ev.total as f32
                        } else {
                            0.0
                        };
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

                        let exit_msg = tokio::select! {
                            status = running.child.wait() => {
                                match status {
                                    Ok(s) => format!("[Launcher] Minecraft exited with {s}"),
                                    Err(e) => format!("[Launcher] Wait error: {e}"),
                                }
                            }
                            _ = kill_rx => {
                                let _ = running.child.kill().await;
                                "[Launcher] Minecraft process killed by user.".to_string()
                            }
                        };
                        let _ = log_tx.send(exit_msg.clone());
                        *state.kill_tx.lock().unwrap() = None;
                        let ui_c = ui_weak_task.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_game_running(false);
                                ui.set_status_text(exit_msg.into());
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

    // === Catalog Browser callbacks ===
    {
        let ui_weak = ui.as_weak();
        let state = Arc::clone(&state);
        let rt = Arc::clone(&rt);
        ui.on_search_catalog(move |provider_str, kind_str, query_str| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let provider = ProviderKind::from_label(provider_str.as_str());
            let kind = if kind_str == "Mods" {
                ContentKind::Mod
            } else {
                ContentKind::Modpack
            };
            let (mc_ver, loader) = if kind == ContentKind::Mod {
                selected_instance(&ui, &state)
                    .map(|i| (Some(i.mc_version), Some(i.loader)))
                    .unwrap_or((None, None))
            } else {
                (None, None)
            };

            ui.set_status_text(format!("Searching {}...", provider.display_name()).into());
            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);
            let q = SearchQuery {
                query: query_str.to_string(),
                provider,
                kind,
                mc_version: mc_ver,
                loader,
                limit: 25,
            };

            rt.spawn(async move {
                let cfg = state.config.lock().unwrap().clone();
                match search_catalog(&state.client, &cfg, &q).await {
                    Ok(items) => {
                        let count = items.len();
                        let ui_items: Vec<CatalogItemUi> = items
                            .into_iter()
                            .map(|it| CatalogItemUi {
                                id: it.id.into(),
                                provider: it.provider.display_name().into(),
                                title: it.title.into(),
                                author: it.author.into(),
                                description: it.description.into(),
                                downloads: format_downloads(it.downloads).into(),
                                is_modpack: it.kind == ContentKind::Modpack,
                            })
                            .collect();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak_task.upgrade() {
                                ui.set_catalog_items(ModelRc::new(VecModel::from(ui_items)));
                                ui.set_status_text(format!("Found {count} results").into());
                            }
                        });
                    }
                    Err(e) => {
                        let msg = format!("Search failed: {e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak_task.upgrade() {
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
        ui.on_install_catalog_item(move |provider_str, id_str, is_modpack| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if provider_str != "Modrinth" {
                ui.set_status_text(
                    format!("1-click install for {provider_str} is coming in Phase 2 (Modrinth works now!).").into(),
                );
                return;
            }
            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);
            let project_id = id_str.to_string();

            if is_modpack {
                ui.set_progress_visible(true);
                ui.set_progress_value(0.0);
                ui.set_status_text("Installing Modrinth modpack...".into());
                rt.spawn(async move {
                    let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<ProgressEvent>();
                    let ui_prog = ui_weak_task.clone();
                    tokio::spawn(async move {
                        while let Some(ev) = prog_rx.recv().await {
                            let frac = if ev.total > 0 { ev.current as f32 / ev.total as f32 } else { 0.0 };
                            let txt = format!("Modpack: {}/{} ({})", ev.current, ev.total, ev.message);
                            let ui_c = ui_prog.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_c.upgrade() {
                                    ui.set_progress_value(frac);
                                    ui.set_status_text(txt.into());
                                }
                            });
                        }
                    });

                    let conc = state.config.lock().unwrap().max_concurrent_downloads;
                    let res = modrinth::install_modpack(
                        &state.client,
                        &state.paths,
                        &project_id,
                        None,
                        conc,
                        Some(&prog_tx),
                    )
                    .await;

                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak_task.upgrade() {
                            ui.set_progress_visible(false);
                            match res {
                                Ok(inst) => {
                                    if let Ok(list) = InstanceManager::new(state.paths.clone()).list() {
                                        *state.instances.lock().unwrap() = list;
                                    }
                                    sync_instances_to_ui(&ui, &state);
                                    ui.set_active_tab(0);
                                    ui.set_status_text(format!("Installed modpack '{}'!", inst.name).into());
                                }
                                Err(e) => ui.set_status_text(format!("Modpack install failed: {e}").into()),
                            }
                        }
                    });
                });
            } else {
                let Some(inst) = selected_instance(&ui, &state) else {
                    ui.set_status_text("Select an instance in the Instances tab first!".into());
                    return;
                };
                ui.set_status_text(format!("Installing mod into '{}'...", inst.name).into());
                rt.spawn(async move {
                    let res = modrinth::install_mod(&state.client, &state.paths, &inst, &project_id).await;
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak_task.upgrade() {
                            match res {
                                Ok(fname) => {
                                    sync_mods_to_ui(&ui, &state);
                                    ui.set_status_text(format!("Installed {fname} into '{}'", inst.name).into());
                                }
                                Err(e) => ui.set_status_text(format!("Mod install failed: {e}").into()),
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
            let client_id = state.config.lock().unwrap().microsoft_client_id.clone();
            ui.set_ms_auth_status("Starting Microsoft OAuth device flow...".into());
            let ui_weak_task = ui.as_weak();
            let state = Arc::clone(&state);

            rt.spawn(async move {
                match start_microsoft_device_code(&state.client, &client_id).await {
                    Ok(prompt) => {
                        let code = prompt.user_code.clone();
                        let url = prompt.verification_uri.clone();
                        let ui_c = ui_weak_task.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_c.upgrade() {
                                ui.set_ms_device_code(code.into());
                                ui.set_ms_verification_url(url.into());
                                ui.set_ms_auth_status("Waiting for you to sign in in your browser...".into());
                            }
                        });

                        match complete_microsoft_device_code(&state.client, &client_id, &prompt).await {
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
                                        ui.set_ms_auth_status(msg.into());
                                    }
                                });
                            }
                        }
                    }
                    Err(e) => {
                        let msg = format!("{e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak_task.upgrade() {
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
        ui.on_save_settings(move |java_path, min_ram, max_ram, jvm_args, ms_cid, cf_key| {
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
                match cfg.save(&state.paths) {
                    Ok(()) => ui.set_status_text("Settings saved".into()),
                    Err(e) => ui.set_status_text(format!("Failed to save settings: {e}").into()),
                }
            }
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
        .map(|i| InstanceItem {
            id: i.id.clone().into(),
            name: i.name.clone().into(),
            group: i.group.clone().into(),
            mc_version: i.mc_version.clone().into(),
            loader: i.loader.display_name().into(),
            loader_version: i.loader_version.clone().unwrap_or_default().into(),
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
        None => "No account selected".to_string(),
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
    ui.set_active_account_label(label.into());
    ui.set_accounts(ModelRc::new(VecModel::from(items)));
}

fn sync_settings_to_ui(ui: &MainWindow, state: &AppState) {
    let cfg = state.config.lock().unwrap();
    ui.set_cfg_java_path(cfg.default_java_path.clone().unwrap_or_default().into());
    ui.set_cfg_min_ram(cfg.default_min_memory_mb as i32);
    ui.set_cfg_max_ram(cfg.default_max_memory_mb as i32);
    ui.set_cfg_jvm_args(cfg.default_jvm_args.clone().into());
    ui.set_cfg_ms_client_id(cfg.microsoft_client_id.clone().into());
    ui.set_cfg_cf_api_key(cfg.curseforge_api_key.clone().into());
}

fn sync_mods_to_ui(ui: &MainWindow, state: &AppState) {
    let Some(inst) = selected_instance(ui, state) else { return };
    let mgr = InstanceManager::new(state.paths.clone());
    if let Ok(mods) = mgr.list_mods(&inst.id) {
        let items: Vec<ModItem> = mods
            .into_iter()
            .map(|m| ModItem {
                file_name: m.file_name.into(),
                enabled: m.enabled,
                size_label: format!("{:.1} KB", m.size_bytes as f64 / 1024.0).into(),
            })
            .collect();
        ui.set_installed_mods(ModelRc::new(VecModel::from(items)));
    }
}

fn selected_instance(ui: &MainWindow, state: &AppState) -> Option<InstanceConfig> {
    let idx = ui.get_selected_instance_index();
    if idx < 0 {
        return None;
    }
    state.filtered_instances.lock().unwrap().get(idx as usize).cloned()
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
