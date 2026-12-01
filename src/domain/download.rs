use std::fmt;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::download_state::DownloadState;

/// Unique identifier for a download item (UUID v4).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DownloadId(pub String);

impl DownloadId {
    /// Generates a new random UUID v4 `DownloadId`.
    pub fn new() -> Self {
        Self(Uuid::new_v4().to_string())
    }
}

impl Default for DownloadId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for DownloadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for DownloadId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl AsRef<str> for DownloadId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Core domain entity representing a single download task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    pub id: DownloadId,
    pub url: url::Url,
    pub file_name: String,
    /// `true` when the user supplied an explicit file name, so the engine must not
    /// override it with a server `Content-Disposition` suggestion.
    pub file_name_custom: bool,
    pub destination: PathBuf,
    pub total_bytes: Option<u64>,
    pub downloaded_bytes: u64,
    pub state: DownloadState,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Download {
    /// Returns the download progress as a fraction in `0.0..=1.0`.
    pub fn progress_fraction(&self) -> f32 {
        match self.total_bytes {
            Some(total) if total > 0 => {
                (self.downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0) as f32
            }
            _ => 0.0,
        }
    }

    /// Returns the download progress as a percentage in `0.0..=100.0`.
    pub fn progress_percent(&self) -> f32 {
        (self.progress_fraction() * 100.0).clamp(0.0, 100.0)
    }

    /// Estimates remaining time in seconds given the current transfer rate in bytes/sec.
    pub fn eta_seconds(&self, bytes_per_sec: f64) -> Option<u64> {
        if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
            return None;
        }
        let total = self.total_bytes?;
        if self.downloaded_bytes >= total {
            return Some(0);
        }
        let remaining = total - self.downloaded_bytes;
        Some((remaining as f64 / bytes_per_sec).ceil() as u64)
    }

    /// Returns the final destination file path (`destination/file_name`).
    pub fn file_path(&self) -> PathBuf {
        self.destination.join(&self.file_name)
    }

    /// Returns the temporary partial file path (`destination/file_name.part`).
    pub fn part_file_path(&self) -> PathBuf {
        self.destination.join(format!("{}.part", self.file_name))
    }

    /// Returns the hostname from the download URL, or an empty string if none.
    pub fn hostname(&self) -> String {
        self.url.host_str().unwrap_or_default().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_download(total_bytes: Option<u64>, downloaded_bytes: u64) -> Download {
        let now = Utc::now();
        Download {
            id: DownloadId::new(),
            url: url::Url::parse("https://example.com/files/archive.tar.gz").unwrap(),
            file_name: "archive.tar.gz".to_string(),
            file_name_custom: false,
            destination: PathBuf::from("/tmp/downloads"),
            total_bytes,
            downloaded_bytes,
            state: DownloadState::Downloading,
            etag: None,
            last_modified: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn download_id_traits_and_uniqueness() {
        let id1 = DownloadId::new();
        let id2 = DownloadId::default();
        assert_ne!(id1, id2);
        assert_eq!(id1.to_string(), id1.as_ref());

        let from_str = DownloadId::from("abc-123".to_string());
        assert_eq!(from_str.as_ref(), "abc-123");
        assert_eq!(from_str.to_string(), "abc-123");
    }

    #[test]
    fn progress_calculation() {
        let d = sample_download(Some(1000), 250);
        assert!((d.progress_fraction() - 0.25).abs() < f32::EPSILON);
        assert!((d.progress_percent() - 25.0).abs() < 0.001);

        let unknown = sample_download(None, 500);
        assert_eq!(unknown.progress_fraction(), 0.0);
        assert_eq!(unknown.progress_percent(), 0.0);

        let zero_total = sample_download(Some(0), 0);
        assert_eq!(zero_total.progress_fraction(), 0.0);

        let over = sample_download(Some(100), 150);
        assert_eq!(over.progress_fraction(), 1.0);
        assert_eq!(over.progress_percent(), 100.0);
    }

    #[test]
    fn eta_calculation() {
        let d = sample_download(Some(1000), 250);
        assert_eq!(d.eta_seconds(250.0), Some(3));
        assert_eq!(d.eta_seconds(100.0), Some(8)); // 750 / 100 = 7.5 -> ceil = 8
        assert_eq!(d.eta_seconds(0.0), None);
        assert_eq!(d.eta_seconds(-10.0), None);
        assert_eq!(d.eta_seconds(f64::NAN), None);
        assert_eq!(d.eta_seconds(f64::INFINITY), None);

        let done = sample_download(Some(1000), 1000);
        assert_eq!(done.eta_seconds(500.0), Some(0));

        let unknown = sample_download(None, 250);
        assert_eq!(unknown.eta_seconds(500.0), None);
    }

    #[test]
    fn paths_and_hostname() {
        let d = sample_download(Some(100), 0);
        assert_eq!(
            d.file_path(),
            PathBuf::from("/tmp/downloads/archive.tar.gz")
        );
        assert_eq!(
            d.part_file_path(),
            PathBuf::from("/tmp/downloads/archive.tar.gz.part")
        );
        assert_eq!(d.hostname(), "example.com");
    }
}
