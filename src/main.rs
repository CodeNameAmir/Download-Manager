use std::path::PathBuf;
use std::rc::Rc;

use slint::{ModelRc, SharedString, VecModel};
use tokio::sync::mpsc;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use cna_dm::app::{AppCoordinator, AppSnapshot};
use cna_dm::commands::{AppCommand, UiNotification};
use cna_dm::config::AppConfig;
use cna_dm::domain::{DownloadId, DownloadState};
use cna_dm::persistence::{Database, DownloadRepository};
use cna_dm::platform::filesystem::AppDirectories;
use cna_dm::platform::integration::{open_file, open_folder, pick_folder};
use cna_dm::utils::formatting::{format_bytes, format_eta, format_speed};
use cna_dm::utils::validation::is_executable_file;

slint::include_modules!();

fn main() -> anyhow::Result<()> {
    init_logging();

    let dirs = AppDirectories::new();
    dirs.ensure_dirs_exist()?;

    let config_path = dirs.config_path();
    let config = AppConfig::load_or_default(&config_path, dirs.default_download_dir.clone());

    let db = Database::open(&dirs.database_path())?;
    let repo = DownloadRepository::new(db);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let (ui_notify_tx, mut ui_notify_rx) = mpsc::channel::<UiNotification>(64);

    let coordinator = runtime.block_on(AppCoordinator::start(
        repo,
        config.clone(),
        config_path,
        ui_notify_tx,
    ))?;

    let cmd_tx = coordinator.command_sender();
    let ui = AppWindow::new()?;

    // Initialize UI from initial snapshot and config
    apply_snapshot_to_ui(&ui, &coordinator.snapshot());
    apply_config_to_ui(&ui, &config);
    ui.set_new_destination(SharedString::from(
        config.default_download_dir.to_string_lossy().as_ref(),
    ));

    // Spawn UI notification forwarder (coalesces updates onto Slint event loop)
    let ui_weak = ui.as_weak();
    let coordinator = std::sync::Arc::new(coordinator);
    let coord_for_events = std::sync::Arc::clone(&coordinator);

    runtime.spawn(async move {
        while let Some(note) = ui_notify_rx.recv().await {
            let ui_handle = ui_weak.clone();
            match note {
                UiNotification::SnapshotUpdated => {
                    let snap = coord_for_events.snapshot();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_handle.upgrade() {
                            apply_snapshot_to_ui(&ui, &snap);
                        }
                    });
                }
                UiNotification::Banner(msg) => {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_handle.upgrade() {
                            ui.set_status_banner(SharedString::from(msg));
                        }
                    });
                }
            }
        }
    });

    wire_ui_callbacks(&ui, cmd_tx.clone(), &coordinator);

    info!("CNA-DM started");
    ui.run()?;

    let _ = cmd_tx.try_send(AppCommand::Shutdown);
    Ok(())
}

fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

fn wire_ui_callbacks(
    ui: &AppWindow,
    cmd_tx: mpsc::Sender<AppCommand>,
    coordinator: &std::sync::Arc<AppCoordinator>,
) {
    {
        let tx = cmd_tx.clone();
        ui.on_request_new_download(move |url, filename, dest| {
            let _ = tx.try_send(AppCommand::NewDownload {
                url: url.to_string(),
                file_name: Some(filename.to_string()).filter(|s| !s.trim().is_empty()),
                destination: Some(PathBuf::from(dest.to_string()))
                    .filter(|p| !p.as_os_str().is_empty()),
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_pick_new_download_folder(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let current = PathBuf::from(ui.get_new_destination().to_string());
                if let Some(picked) = pick_folder(Some(&current)) {
                    ui.set_new_destination(SharedString::from(picked.to_string_lossy().as_ref()));
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_pick_settings_folder(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut settings = ui.get_settings();
                let current = PathBuf::from(settings.default_dir.to_string());
                if let Some(picked) = pick_folder(Some(&current)) {
                    settings.default_dir = SharedString::from(picked.to_string_lossy().as_ref());
                    ui.set_settings(settings);
                }
            }
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_pause_download(move |id| {
            let _ = tx.try_send(AppCommand::PauseDownload {
                id: DownloadId::from(id.to_string()),
            });
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_resume_download(move |id| {
            let _ = tx.try_send(AppCommand::ResumeDownload {
                id: DownloadId::from(id.to_string()),
            });
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_cancel_download(move |id| {
            let _ = tx.try_send(AppCommand::CancelDownload {
                id: DownloadId::from(id.to_string()),
            });
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_retry_download(move |id| {
            let _ = tx.try_send(AppCommand::RetryDownload {
                id: DownloadId::from(id.to_string()),
            });
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_remove_download(move |id| {
            let _ = tx.try_send(AppCommand::RemoveDownload {
                id: DownloadId::from(id.to_string()),
            });
        });
    }

    {
        let coord = std::sync::Arc::clone(coordinator);
        let ui_weak = ui.as_weak();
        ui.on_open_file(move |id| {
            let snap = coord.snapshot();
            let target_id = DownloadId::from(id.to_string());
            if let Some(view) = snap.downloads.iter().find(|v| v.download.id == target_id) {
                let path = view.download.file_path();
                if is_executable_file(&path) {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_exec_warning_path(SharedString::from(
                            path.to_string_lossy().as_ref(),
                        ));
                        ui.set_show_exec_warning(true);
                    }
                } else if let Err(err) = open_file(&path) {
                    error!(error = %err, "failed to open file");
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_status_banner(SharedString::from(format!(
                            "Failed to open file: {err}"
                        )));
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_confirm_open_executable(move |path_str| {
            let path = PathBuf::from(path_str.to_string());
            if let Err(err) = open_file(&path) {
                error!(error = %err, "failed to open executable");
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status_banner(SharedString::from(format!("Failed to open file: {err}")));
                }
            }
        });
    }

    {
        let coord = std::sync::Arc::clone(coordinator);
        let ui_weak = ui.as_weak();
        ui.on_open_folder(move |id| {
            let snap = coord.snapshot();
            let target_id = DownloadId::from(id.to_string());
            if let Some(view) = snap.downloads.iter().find(|v| v.download.id == target_id) {
                if let Err(err) = open_folder(&view.download.destination) {
                    error!(error = %err, "failed to open folder");
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_status_banner(SharedString::from(format!(
                            "Failed to open folder: {err}"
                        )));
                    }
                }
            }
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_pause_all(move || {
            let _ = tx.try_send(AppCommand::PauseAll);
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_resume_all(move || {
            let _ = tx.try_send(AppCommand::ResumeAll);
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_clear_completed(move || {
            let _ = tx.try_send(AppCommand::ClearCompleted);
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_clear_failed(move || {
            let _ = tx.try_send(AppCommand::ClearFailed);
        });
    }

    {
        let coord = std::sync::Arc::clone(coordinator);
        let ui_weak = ui.as_weak();
        ui.on_search_changed(move |query| {
            if let Some(ui) = ui_weak.upgrade() {
                // Keep the UI property authoritative even if the callback fires
                // before the two-way binding has propagated.
                ui.set_search_query(query);
                apply_snapshot_to_ui(&ui, &coord.snapshot());
            }
        });
    }

    {
        let tx = cmd_tx;
        let coord = std::sync::Arc::clone(coordinator);
        ui.on_save_settings(move |s| {
            let mut cfg = coord.config();
            cfg.max_concurrent_downloads = (s.max_concurrent.max(1)) as usize;
            cfg.default_download_dir = PathBuf::from(s.default_dir.to_string());
            cfg.connect_timeout_secs = (s.timeout_secs.max(5)) as u64;
            cfg.max_retries = s.max_retries.max(0) as u32;
            cfg.multi_connection_enabled = s.multi_connection;
            cfg.connections_per_download = (s.connections_per_download.max(1)) as usize;
            let _ = tx.try_send(AppCommand::UpdateSettings { config: cfg });
        });
    }
}

fn apply_config_to_ui(ui: &AppWindow, config: &AppConfig) {
    ui.set_settings(SettingsData {
        max_concurrent: config.max_concurrent_downloads as i32,
        default_dir: SharedString::from(config.default_download_dir.to_string_lossy().as_ref()),
        timeout_secs: config.connect_timeout_secs as i32,
        max_retries: config.max_retries as i32,
        multi_connection: config.multi_connection_enabled,
        connections_per_download: config.connections_per_download as i32,
    });
}

fn apply_snapshot_to_ui(ui: &AppWindow, snap: &AppSnapshot) {
    ui.set_stats(DashboardStats {
        active_count: snap.stats.active_count as i32,
        queued_count: snap.stats.queued_count as i32,
        completed_count: snap.stats.completed_count as i32,
        failed_count: snap.stats.failed_count as i32,
        cancelled_count: snap.stats.cancelled_count as i32,
        total_speed_text: SharedString::from(format_speed(snap.stats.total_speed_bytes_per_sec)),
    });

    let items: Vec<DownloadItemData> = snap
        .downloads
        .iter()
        .map(|view| {
            let dl = &view.download;
            let size_text = dl
                .total_bytes
                .map(format_bytes)
                .unwrap_or_else(|| "Unknown".to_owned());
            let downloaded_text = format_bytes(dl.downloaded_bytes);
            let speed_text = if dl.state == DownloadState::Downloading {
                format_speed(view.speed_bytes_per_sec)
            } else {
                "--".to_owned()
            };
            let eta_text = if dl.state == DownloadState::Downloading {
                format_eta(dl.eta_seconds(view.speed_bytes_per_sec))
            } else {
                "--".to_owned()
            };

            DownloadItemData {
                id: SharedString::from(dl.id.0.as_str()),
                file_name: SharedString::from(dl.file_name.as_str()),
                hostname: SharedString::from(dl.hostname()),
                size_text: SharedString::from(size_text),
                downloaded_text: SharedString::from(downloaded_text),
                progress: dl.progress_fraction(),
                speed_text: SharedString::from(speed_text),
                eta_text: SharedString::from(eta_text),
                state: SharedString::from(dl.state.as_str()),
                state_label: SharedString::from(dl.state.display_name()),
                error_message: SharedString::from(dl.error_message.as_deref().unwrap_or("")),
                can_pause: matches!(
                    dl.state,
                    DownloadState::Queued
                        | DownloadState::Preparing
                        | DownloadState::Downloading
                        | DownloadState::Retrying
                ),
                can_resume: dl.state == DownloadState::Paused,
                can_cancel: !dl.state.is_terminal(),
                is_completed: dl.state == DownloadState::Completed,
                is_failed: dl.state == DownloadState::Failed,
            }
        })
        .collect();

    let query = ui
        .get_search_query()
        .to_string()
        .trim()
        .to_ascii_lowercase();
    let filtered: Vec<DownloadItemData> = if query.is_empty() {
        items.clone()
    } else {
        items
            .iter()
            .filter(|item| {
                item.file_name.to_ascii_lowercase().contains(&query)
                    || item.hostname.to_ascii_lowercase().contains(&query)
                    || item.state.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect()
    };

    ui.set_downloads(ModelRc::new(Rc::new(VecModel::from(items))));
    ui.set_filtered_downloads(ModelRc::new(Rc::new(VecModel::from(filtered))));
}
