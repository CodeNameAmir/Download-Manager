use std::collections::HashMap;

use crate::domain::{Download, DownloadId, DownloadState};

/// Live view of a single download including transient speed metrics.
#[derive(Debug, Clone)]
pub struct DownloadView {
    pub download: Download,
    pub speed_bytes_per_sec: f64,
}

/// Aggregate dashboard statistics derived from application state.
#[derive(Debug, Clone, Default)]
pub struct AggregateStats {
    pub active_count: usize,
    pub queued_count: usize,
    pub completed_count: usize,
    pub failed_count: usize,
    pub cancelled_count: usize,
    pub total_speed_bytes_per_sec: f64,
}

/// In-memory application state managed by the Application layer.
#[derive(Debug, Default)]
pub struct ApplicationState {
    downloads: HashMap<DownloadId, DownloadView>,
    order: Vec<DownloadId>,
}

impl ApplicationState {
    /// Creates an empty `ApplicationState`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Initializes state from persisted downloads (ordered newest first).
    pub fn load_initial(&mut self, items: Vec<Download>) {
        self.downloads.clear();
        self.order.clear();
        for item in items {
            let id = item.id.clone();
            self.order.push(id.clone());
            self.downloads.insert(
                id,
                DownloadView {
                    download: item,
                    speed_bytes_per_sec: 0.0,
                },
            );
        }
    }

    /// Inserts a newly created download at the top of the list.
    pub fn insert(&mut self, download: Download) {
        let id = download.id.clone();
        if !self.downloads.contains_key(&id) {
            self.order.insert(0, id.clone());
        }
        self.downloads.insert(
            id,
            DownloadView {
                download,
                speed_bytes_per_sec: 0.0,
            },
        );
    }

    /// Returns a reference to a download by ID.
    pub fn get(&self, id: &DownloadId) -> Option<&DownloadView> {
        self.downloads.get(id)
    }

    /// Returns a mutable reference to a download by ID.
    pub fn get_mut(&mut self, id: &DownloadId) -> Option<&mut DownloadView> {
        self.downloads.get_mut(id)
    }

    /// Removes a download from in-memory state.
    pub fn remove(&mut self, id: &DownloadId) -> Option<DownloadView> {
        self.order.retain(|existing| existing != id);
        self.downloads.remove(id)
    }

    /// Returns an ordered snapshot of all downloads.
    pub fn ordered_views(&self) -> Vec<DownloadView> {
        self.order
            .iter()
            .filter_map(|id| self.downloads.get(id).cloned())
            .collect()
    }

    /// Computes aggregate counts and total speed across all downloads.
    pub fn aggregate_stats(&self) -> AggregateStats {
        let mut stats = AggregateStats::default();
        for view in self.downloads.values() {
            match view.download.state {
                DownloadState::Preparing
                | DownloadState::Downloading
                | DownloadState::Pausing
                | DownloadState::Retrying => {
                    stats.active_count += 1;
                    stats.total_speed_bytes_per_sec += view.speed_bytes_per_sec;
                }
                DownloadState::Queued => stats.queued_count += 1,
                DownloadState::Completed => stats.completed_count += 1,
                DownloadState::Failed => stats.failed_count += 1,
                DownloadState::Cancelled => stats.cancelled_count += 1,
                DownloadState::Paused => {}
            }
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::path::PathBuf;
    use url::Url;

    fn sample_download(name: &str, state: DownloadState) -> Download {
        let now = Utc::now();
        Download {
            id: DownloadId::new(),
            url: Url::parse("https://example.com/file.bin").expect("valid url"),
            file_name: name.to_owned(),
            file_name_custom: false,
            destination: PathBuf::from("/tmp"),
            total_bytes: Some(1000),
            downloaded_bytes: 0,
            state,
            etag: None,
            last_modified: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn aggregate_stats_counts_states_and_speed() {
        let mut state = ApplicationState::new();
        let d1 = sample_download("a.bin", DownloadState::Downloading);
        let d1_id = d1.id.clone();
        let d2 = sample_download("b.bin", DownloadState::Queued);
        let d3 = sample_download("c.bin", DownloadState::Completed);
        let d4 = sample_download("d.bin", DownloadState::Failed);
        let d5 = sample_download("e.bin", DownloadState::Cancelled);

        state.insert(d1);
        state.insert(d2);
        state.insert(d3);
        state.insert(d4);
        state.insert(d5);

        if let Some(view) = state.get_mut(&d1_id) {
            view.speed_bytes_per_sec = 2048.0;
        }

        let stats = state.aggregate_stats();
        assert_eq!(stats.active_count, 1);
        assert_eq!(stats.queued_count, 1);
        assert_eq!(stats.completed_count, 1);
        assert_eq!(stats.failed_count, 1);
        assert_eq!(stats.cancelled_count, 1);
        assert!((stats.total_speed_bytes_per_sec - 2048.0).abs() < f64::EPSILON);
    }
}
