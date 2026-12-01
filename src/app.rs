use chrono::Utc;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{error, info, warn};

use crate::commands::{AppCommand, UiNotification};
use crate::config::AppConfig;
use crate::domain::{Download, DownloadId, DownloadState};
use crate::engine::downloader::DownloadEvent;
use crate::engine::http_client::build_http_client;
use crate::engine::retry::RetryPolicy;
use crate::engine::scheduler::DownloadScheduler;
use crate::persistence::DownloadRepository;
use crate::state::{AggregateStats, ApplicationState, DownloadView};
use crate::utils::validation::{
    extract_filename_from_url, redact_url_for_logging, resolve_safe_destination,
    resolve_unique_filename, sanitize_filename, validate_url,
};

const COMMAND_CHANNEL_CAPACITY: usize = 64;
const EVENT_CHANNEL_CAPACITY: usize = 256;
const DB_PROGRESS_SYNC_INTERVAL: Duration = Duration::from_secs(2);

/// Shared read-only snapshot of application state for the Presentation layer.
#[derive(Debug, Clone, Default)]
pub struct AppSnapshot {
    pub downloads: Vec<DownloadView>,
    pub stats: AggregateStats,
}

/// Application layer coordinator bridging Presentation, Download Engine, and Persistence.
pub struct AppCoordinator {
    cmd_tx: mpsc::Sender<AppCommand>,
    snapshot: Arc<RwLock<AppSnapshot>>,
    config: Arc<RwLock<AppConfig>>,
}

impl AppCoordinator {
    /// Starts the Application coordinator on the Tokio runtime and returns its handle.
    pub async fn start(
        repo: DownloadRepository,
        config: AppConfig,
        config_path: PathBuf,
        ui_notify_tx: mpsc::Sender<UiNotification>,
    ) -> anyhow::Result<Self> {
        let recovered = repo.recover_interrupted().await?;
        if recovered > 0 {
            info!(recovered, "recovered interrupted downloads to paused state");
        }

        let initial_downloads = repo.list_all().await?;
        let mut state = ApplicationState::new();
        state.load_initial(initial_downloads);

        let initial_snapshot = AppSnapshot {
            downloads: state.ordered_views(),
            stats: state.aggregate_stats(),
        };

        let snapshot = Arc::new(RwLock::new(initial_snapshot));
        let shared_config = Arc::new(RwLock::new(config.clone()));

        let client = build_http_client(config.connect_timeout_secs)?;
        let retry_policy = RetryPolicy::new(config.max_retries, config.retry_backoff_ms);

        let (cmd_tx, cmd_rx) = mpsc::channel::<AppCommand>(COMMAND_CHANNEL_CAPACITY);
        let (event_tx, event_rx) = mpsc::channel::<DownloadEvent>(EVENT_CHANNEL_CAPACITY);

        let scheduler = DownloadScheduler::new(
            config.max_concurrent_downloads,
            client,
            retry_policy,
            event_tx,
        );
        scheduler.update_settings(&config);

        // Re-enqueue downloads that were still waiting in the queue when the
        // application last exited, so they are not stranded forever.
        for view in state.ordered_views() {
            if view.download.state == DownloadState::Queued {
                scheduler.enqueue(view.download);
            }
        }

        let loop_snapshot = Arc::clone(&snapshot);
        let loop_config = Arc::clone(&shared_config);

        tokio::spawn(async move {
            run_coordinator_loop(
                state,
                repo,
                scheduler,
                loop_config,
                config_path,
                loop_snapshot,
                cmd_rx,
                event_rx,
                ui_notify_tx,
            )
            .await;
        });

        Ok(Self {
            cmd_tx,
            snapshot,
            config: shared_config,
        })
    }

    /// Returns a sender for issuing commands to the Application layer.
    pub fn command_sender(&self) -> mpsc::Sender<AppCommand> {
        self.cmd_tx.clone()
    }

    /// Reads the latest coalesced state snapshot without blocking on the database or engine.
    pub fn snapshot(&self) -> AppSnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Reads the current application configuration.
    pub fn config(&self) -> AppConfig {
        self.config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_coordinator_loop(
    mut state: ApplicationState,
    repo: DownloadRepository,
    scheduler: DownloadScheduler,
    shared_config: Arc<RwLock<AppConfig>>,
    config_path: PathBuf,
    shared_snapshot: Arc<RwLock<AppSnapshot>>,
    mut cmd_rx: mpsc::Receiver<AppCommand>,
    mut event_rx: mpsc::Receiver<DownloadEvent>,
    ui_notify_tx: mpsc::Sender<UiNotification>,
) {
    let mut last_db_progress_sync: std::collections::HashMap<DownloadId, Instant> =
        std::collections::HashMap::new();

    loop {
        tokio::select! {
            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    AppCommand::NewDownload { url, file_name, destination } => {
                        handle_new_download(
                            &mut state,
                            &repo,
                            &scheduler,
                            &shared_config,
                            &ui_notify_tx,
                            url,
                            file_name,
                            destination,
                        ).await;
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::PauseDownload { id } => {
                        if let Some(view) = state.get_mut(&id) {
                            if view.download.state.can_transition_to(DownloadState::Pausing) {
                                let _ = view.download.state.transition_to(DownloadState::Pausing);
                                view.speed_bytes_per_sec = 0.0;
                            }
                        }
                        if !scheduler.pause(&id) {
                            // If not active in scheduler (e.g. queued edge), persist Paused directly
                            if let Some(view) = state.get_mut(&id) {
                                if view.download.state.can_transition_to(DownloadState::Paused) {
                                    let _ = view.download.state.transition_to(DownloadState::Paused);
                                    let _ = repo.update_state(&id, DownloadState::Paused, None).await;
                                }
                            }
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::ResumeDownload { id } => {
                        if let Some(view) = state.get_mut(&id) {
                            if view.download.state.can_transition_to(DownloadState::Queued) {
                                let _ = view.download.state.transition_to(DownloadState::Queued);
                                view.download.error_message = None;
                                view.download.updated_at = Utc::now();
                                let dl_clone = view.download.clone();
                                if let Err(err) = repo.update_state(&id, DownloadState::Queued, None).await {
                                    error!(error = %err, "failed to persist resumed download state");
                                }
                                scheduler.enqueue(dl_clone);
                            }
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::CancelDownload { id } => {
                        if !scheduler.cancel(&id) {
                            if let Some(view) = state.get_mut(&id) {
                                if view.download.state.can_transition_to(DownloadState::Cancelled) {
                                    let _ = view.download.state.transition_to(DownloadState::Cancelled);
                                    view.speed_bytes_per_sec = 0.0;
                                    let _ = tokio::fs::remove_file(view.download.part_file_path()).await;
                                    let _ = repo.update_state(&id, DownloadState::Cancelled, None).await;
                                }
                            }
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::RetryDownload { id } => {
                        if let Some(view) = state.get_mut(&id) {
                            if view.download.state.can_transition_to(DownloadState::Queued) {
                                let _ = view.download.state.transition_to(DownloadState::Queued);
                                view.download.error_message = None;
                                view.download.updated_at = Utc::now();
                                let dl_clone = view.download.clone();
                                let _ = repo.update_state(&id, DownloadState::Queued, None).await;
                                scheduler.enqueue(dl_clone);
                            }
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::RemoveDownload { id } => {
                        let was_active = scheduler.cancel(&id);
                        if let Some(removed) = state.remove(&id) {
                            // An active task removes its own `.part` file once its
                            // handles are closed; doing it here could fail on Windows
                            // while the engine still holds the file open.
                            if !was_active && removed.download.state != DownloadState::Completed {
                                let _ =
                                    tokio::fs::remove_file(removed.download.part_file_path()).await;
                            }
                        }
                        if let Err(err) = repo.delete(&id).await {
                            error!(error = %err, "failed to delete download record");
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::PauseAll => {
                        let ids: Vec<DownloadId> = state
                            .ordered_views()
                            .into_iter()
                            .filter(|v| {
                                matches!(
                                    v.download.state,
                                    DownloadState::Queued
                                        | DownloadState::Preparing
                                        | DownloadState::Downloading
                                        | DownloadState::Retrying
                                )
                            })
                            .map(|v| v.download.id)
                            .collect();
                        for id in ids {
                            if let Some(view) = state.get_mut(&id) {
                                if view
                                    .download
                                    .state
                                    .can_transition_to(DownloadState::Pausing)
                                {
                                    let _ =
                                        view.download.state.transition_to(DownloadState::Pausing);
                                }
                                view.speed_bytes_per_sec = 0.0;
                            }
                            if !scheduler.pause(&id) {
                                if let Some(view) = state.get_mut(&id) {
                                    if view
                                        .download
                                        .state
                                        .can_transition_to(DownloadState::Paused)
                                    {
                                        let _ = view
                                            .download
                                            .state
                                            .transition_to(DownloadState::Paused);
                                        let _ = repo
                                            .update_state(&id, DownloadState::Paused, None)
                                            .await;
                                    }
                                }
                            }
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::ResumeAll => {
                        let ids: Vec<DownloadId> = state
                            .ordered_views()
                            .into_iter()
                            .filter(|v| v.download.state == DownloadState::Paused)
                            .map(|v| v.download.id)
                            .collect();
                        for id in ids {
                            if let Some(view) = state.get_mut(&id) {
                                if view.download.state.can_transition_to(DownloadState::Queued) {
                                    let _ = view.download.state.transition_to(DownloadState::Queued);
                                    view.download.error_message = None;
                                    view.download.updated_at = Utc::now();
                                    let dl_clone = view.download.clone();
                                    let _ = repo.update_state(&id, DownloadState::Queued, None).await;
                                    scheduler.enqueue(dl_clone);
                                }
                            }
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::ClearCompleted => {
                        let ids: Vec<DownloadId> = state
                            .ordered_views()
                            .into_iter()
                            .filter(|v| v.download.state == DownloadState::Completed)
                            .map(|v| v.download.id)
                            .collect();
                        for id in ids {
                            state.remove(&id);
                        }
                        if let Err(err) = repo.delete_by_state(DownloadState::Completed).await {
                            error!(error = %err, "failed to clear completed downloads");
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::ClearFailed => {
                        let ids: Vec<DownloadId> = state
                            .ordered_views()
                            .into_iter()
                            .filter(|v| {
                                matches!(
                                    v.download.state,
                                    DownloadState::Failed | DownloadState::Cancelled
                                )
                            })
                            .map(|v| v.download.id)
                            .collect();
                        for id in ids {
                            if let Some(removed) = state.remove(&id) {
                                let _ =
                                    tokio::fs::remove_file(removed.download.part_file_path()).await;
                            }
                        }
                        for terminal in [DownloadState::Failed, DownloadState::Cancelled] {
                            if let Err(err) = repo.delete_by_state(terminal).await {
                                error!(error = %err, "failed to clear failed/cancelled downloads");
                            }
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    AppCommand::UpdateSettings { config } => {
                        scheduler.update_settings(&config);
                        if let Err(err) = config.save(&config_path) {
                            warn!(error = %err, "failed to save config");
                            let _ = ui_notify_tx.try_send(UiNotification::Banner(format!("Failed to save settings: {err}")));
                        } else {
                            *shared_config.write().unwrap_or_else(|p| p.into_inner()) = config;
                            let _ = ui_notify_tx.try_send(UiNotification::Banner("Settings saved.".to_owned()));
                        }
                    }
                    AppCommand::Shutdown => {
                        info!("application coordinator shutting down");
                        // Persist the latest in-memory progress before exiting so a
                        // restart resumes from an accurate offset.
                        for view in state.ordered_views() {
                            let download = view.download;
                            if download.state.is_terminal() {
                                continue;
                            }
                            if let Err(err) = repo
                                .update_progress(
                                    &download.id,
                                    download.downloaded_bytes,
                                    download.total_bytes,
                                )
                                .await
                            {
                                warn!(error = %err, "failed to flush progress on shutdown");
                            }
                            if let Err(err) = repo
                                .update_state(
                                    &download.id,
                                    download.state,
                                    download.error_message.as_deref(),
                                )
                                .await
                            {
                                warn!(error = %err, "failed to flush state on shutdown");
                            }
                        }
                        break;
                    }
                }
            }
            Some(event) = event_rx.recv() => {
                match event {
                    DownloadEvent::StateChanged { id, state: new_state, error } => {
                        if let Some(view) = state.get_mut(&id) {
                            if view.download.state != new_state {
                                if let Err(err) = view.download.state.transition_to(new_state) {
                                    warn!(error = %err, "forced state sync from engine");
                                    view.download.state = new_state;
                                }
                            }
                            view.download.error_message = error.clone();
                            view.download.updated_at = Utc::now();
                            if !new_state.is_active() {
                                view.speed_bytes_per_sec = 0.0;
                            }
                            let downloaded = view.download.downloaded_bytes;
                            let total = view.download.total_bytes;
                            if let Err(err) = repo.update_progress(&id, downloaded, total).await {
                                warn!(error = %err, "failed to sync progress on state change");
                            }
                            if let Err(err) = repo.update_state(&id, new_state, error.as_deref()).await {
                                warn!(error = %err, "failed to persist state change");
                            }
                        }
                        if !new_state.is_active() {
                            last_db_progress_sync.remove(&id);
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    DownloadEvent::MetadataDiscovered { id, total_bytes, etag, last_modified } => {
                        if let Some(view) = state.get_mut(&id) {
                            view.download.total_bytes = total_bytes;
                            view.download.etag = etag.clone();
                            view.download.last_modified = last_modified.clone();
                            view.download.updated_at = Utc::now();
                        }
                        if let Err(err) = repo.update_metadata(&id, total_bytes, etag.as_deref(), last_modified.as_deref()).await {
                            warn!(error = %err, "failed to persist metadata");
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    DownloadEvent::Progress { id, downloaded_bytes, total_bytes, speed_bytes_per_sec } => {
                        if let Some(view) = state.get_mut(&id) {
                            view.download.downloaded_bytes = downloaded_bytes;
                            if total_bytes.is_some() {
                                view.download.total_bytes = total_bytes;
                            }
                            view.speed_bytes_per_sec = speed_bytes_per_sec;
                            view.download.updated_at = Utc::now();
                        }
                        let should_sync_db = last_db_progress_sync
                            .get(&id)
                            .is_none_or(|t| t.elapsed() >= DB_PROGRESS_SYNC_INTERVAL);
                        if should_sync_db {
                            last_db_progress_sync.insert(id.clone(), Instant::now());
                            let _ = repo.update_progress(&id, downloaded_bytes, total_bytes).await;
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    DownloadEvent::Completed { id, total_bytes } => {
                        if let Some(view) = state.get_mut(&id) {
                            view.download.downloaded_bytes = total_bytes;
                            view.download.total_bytes = Some(total_bytes);
                            view.speed_bytes_per_sec = 0.0;
                            view.download.updated_at = Utc::now();
                        }
                        let _ = repo.update_progress(&id, total_bytes, Some(total_bytes)).await;
                        last_db_progress_sync.remove(&id);
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                    DownloadEvent::FileNameResolved { id, file_name } => {
                        if let Some(view) = state.get_mut(&id) {
                            view.download.file_name = file_name.clone();
                            view.download.updated_at = Utc::now();
                            if let Err(err) = repo.update_file_name(&id, &file_name).await {
                                warn!(error = %err, "failed to persist resolved file name");
                            }
                        }
                        publish_snapshot(&state, &shared_snapshot, &ui_notify_tx);
                    }
                }
            }
            else => break,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_new_download(
    state: &mut ApplicationState,
    repo: &DownloadRepository,
    scheduler: &DownloadScheduler,
    shared_config: &Arc<RwLock<AppConfig>>,
    ui_notify_tx: &mpsc::Sender<UiNotification>,
    raw_url: String,
    custom_filename: Option<String>,
    custom_destination: Option<PathBuf>,
) {
    let parsed_url = match validate_url(&raw_url) {
        Ok(u) => u,
        Err(err) => {
            let _ = ui_notify_tx.try_send(UiNotification::Banner(format!("Invalid URL: {err}")));
            return;
        }
    };

    let default_dir = shared_config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .default_download_dir
        .clone();
    let dest_dir = custom_destination
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(default_dir);

    if let Err(err) = tokio::fs::create_dir_all(&dest_dir).await {
        let _ = ui_notify_tx.try_send(UiNotification::Banner(format!(
            "Cannot create destination folder: {err}"
        )));
        return;
    }

    let file_name_custom = custom_filename.is_some();
    let raw_name = custom_filename
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| extract_filename_from_url(&parsed_url));

    let sanitized_name = match sanitize_filename(&raw_name) {
        Ok(name) => name,
        Err(err) => {
            let _ =
                ui_notify_tx.try_send(UiNotification::Banner(format!("Invalid filename: {err}")));
            return;
        }
    };

    if let Err(err) = resolve_safe_destination(&dest_dir, &sanitized_name) {
        let _ = ui_notify_tx.try_send(UiNotification::Banner(format!("Unsafe destination: {err}")));
        return;
    }

    // Reserve the `.part` name atomically so two downloads added back-to-back with
    // the same file name cannot both claim it.
    let file_name = match reserve_unique_filename(&dest_dir, &sanitized_name).await {
        Ok(name) => name,
        Err(err) => {
            let _ = ui_notify_tx.try_send(UiNotification::Banner(format!(
                "Cannot reserve destination file: {err}"
            )));
            return;
        }
    };

    let now = Utc::now();
    let download = Download {
        id: DownloadId::new(),
        url: parsed_url.clone(),
        file_name,
        file_name_custom,
        destination: dest_dir,
        total_bytes: None,
        downloaded_bytes: 0,
        state: DownloadState::Queued,
        etag: None,
        last_modified: None,
        error_message: None,
        created_at: now,
        updated_at: now,
    };

    info!(
        id = %download.id,
        url = %redact_url_for_logging(&parsed_url),
        file = %download.file_name,
        "enqueuing new download"
    );

    if let Err(err) = repo.insert(&download).await {
        error!(error = %err, "failed to insert download record");
        let _ = tokio::fs::remove_file(download.part_file_path()).await;
        let _ = ui_notify_tx.try_send(UiNotification::Banner(format!("Database error: {err}")));
        return;
    }

    state.insert(download.clone());
    scheduler.enqueue(download);
}

/// Reserves a unique `*.part` name by creating the file with `create_new`, retrying
/// with the next available suffix when another download already claimed it.
async fn reserve_unique_filename(dir: &Path, base: &str) -> std::io::Result<String> {
    let mut candidate = resolve_unique_filename(dir, base);
    for _ in 0..100 {
        let part_path = dir.join(format!("{candidate}.part"));
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part_path)
            .await
        {
            Ok(_) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = resolve_unique_filename(dir, base);
            }
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not reserve a unique file name",
    ))
}

fn publish_snapshot(
    state: &ApplicationState,
    shared_snapshot: &Arc<RwLock<AppSnapshot>>,
    ui_notify_tx: &mpsc::Sender<UiNotification>,
) {
    let snap = AppSnapshot {
        downloads: state.ordered_views(),
        stats: state.aggregate_stats(),
    };
    *shared_snapshot.write().unwrap_or_else(|p| p.into_inner()) = snap;
    let _ = ui_notify_tx.try_send(UiNotification::SnapshotUpdated);
}
