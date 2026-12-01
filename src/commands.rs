use std::path::PathBuf;

use crate::config::AppConfig;
use crate::domain::DownloadId;

/// Commands sent from the Presentation layer to the Application layer over a bounded channel.
#[derive(Debug, Clone)]
pub enum AppCommand {
    /// Create and enqueue a new download.
    NewDownload {
        url: String,
        file_name: Option<String>,
        destination: Option<PathBuf>,
    },
    /// Pause an active or queued download.
    PauseDownload { id: DownloadId },
    /// Resume a paused download.
    ResumeDownload { id: DownloadId },
    /// Cancel an active, queued, or paused download.
    CancelDownload { id: DownloadId },
    /// Retry a failed download.
    RetryDownload { id: DownloadId },
    /// Remove a download record from history.
    RemoveDownload { id: DownloadId },
    /// Pause all active or queued downloads.
    PauseAll,
    /// Resume all paused downloads.
    ResumeAll,
    /// Clear all completed downloads from history (does not delete files on disk).
    ClearCompleted,
    /// Clear all failed downloads from history.
    ClearFailed,
    /// Update application settings and persist them.
    UpdateSettings { config: AppConfig },
    /// Gracefully shut down the application coordinator.
    Shutdown,
}

/// Notifications emitted by the Application layer to the Presentation layer.
#[derive(Debug, Clone)]
pub enum UiNotification {
    /// Coalesced full state snapshot for the UI.
    SnapshotUpdated,
    /// Non-blocking status banner message for user feedback.
    Banner(String),
}
