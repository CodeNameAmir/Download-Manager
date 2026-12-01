use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const DEFAULT_MAX_CONCURRENT_DOWNLOADS: usize = 3;
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 30;
const DEFAULT_MAX_RETRIES: u32 = 3;
const DEFAULT_RETRY_BACKOFF_MS: u64 = 1000;
const DEFAULT_MULTI_CONNECTION_ENABLED: bool = false;
const DEFAULT_CONNECTIONS_PER_DOWNLOAD: usize = 4;

fn default_max_concurrent_downloads() -> usize {
    DEFAULT_MAX_CONCURRENT_DOWNLOADS
}

fn default_connect_timeout_secs() -> u64 {
    DEFAULT_CONNECT_TIMEOUT_SECS
}

fn default_max_retries() -> u32 {
    DEFAULT_MAX_RETRIES
}

fn default_retry_backoff_ms() -> u64 {
    DEFAULT_RETRY_BACKOFF_MS
}

fn default_multi_connection_enabled() -> bool {
    DEFAULT_MULTI_CONNECTION_ENABLED
}

fn default_connections_per_download() -> usize {
    DEFAULT_CONNECTIONS_PER_DOWNLOAD
}

/// Persistent application configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_max_concurrent_downloads")]
    pub max_concurrent_downloads: usize,
    pub default_download_dir: PathBuf,
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: u64,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_retry_backoff_ms")]
    pub retry_backoff_ms: u64,
    #[serde(default = "default_multi_connection_enabled")]
    pub multi_connection_enabled: bool,
    #[serde(default = "default_connections_per_download")]
    pub connections_per_download: usize,
}

impl AppConfig {
    /// Creates a new `AppConfig` with default settings and the given download directory.
    pub fn with_default_dir(default_dir: PathBuf) -> Self {
        Self {
            max_concurrent_downloads: DEFAULT_MAX_CONCURRENT_DOWNLOADS,
            default_download_dir: default_dir,
            connect_timeout_secs: DEFAULT_CONNECT_TIMEOUT_SECS,
            max_retries: DEFAULT_MAX_RETRIES,
            retry_backoff_ms: DEFAULT_RETRY_BACKOFF_MS,
            multi_connection_enabled: DEFAULT_MULTI_CONNECTION_ENABLED,
            connections_per_download: DEFAULT_CONNECTIONS_PER_DOWNLOAD,
        }
    }

    /// Loads configuration from `path`, falling back to defaults if missing or invalid.
    pub fn load_or_default(path: &Path, default_dir: PathBuf) -> AppConfig {
        match std::fs::read_to_string(path) {
            Ok(contents) => match serde_json::from_str::<AppConfig>(&contents) {
                Ok(cfg) => cfg,
                Err(err) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %err,
                        "failed to parse config file; using defaults"
                    );
                    Self::with_default_dir(default_dir)
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Self::with_default_dir(default_dir)
            }
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to read config file; using defaults"
                );
                Self::with_default_dir(default_dir)
            }
        }
    }

    /// Persists the configuration as pretty-printed JSON to `path`.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_values_match_spec() {
        let dir = PathBuf::from("/tmp/cna-downloads");
        let cfg = AppConfig::with_default_dir(dir.clone());
        assert_eq!(cfg.max_concurrent_downloads, 3);
        assert_eq!(cfg.default_download_dir, dir);
        assert_eq!(cfg.connect_timeout_secs, 30);
        assert_eq!(cfg.max_retries, 3);
        assert_eq!(cfg.retry_backoff_ms, 1000);
        assert!(!cfg.multi_connection_enabled);
        assert_eq!(cfg.connections_per_download, 4);
    }

    #[test]
    fn load_or_default_when_missing_returns_default() {
        let temp = tempfile::tempdir().unwrap();
        let config_path = temp.path().join("nonexistent/config.json");
        let default_dir = temp.path().join("downloads");

        let cfg = AppConfig::load_or_default(&config_path, default_dir.clone());
        assert_eq!(cfg, AppConfig::with_default_dir(default_dir));
    }

    #[test]
    fn save_and_load_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let config_path = temp.path().join("nested/config.json");
        let default_dir = temp.path().join("downloads");

        let mut cfg = AppConfig::with_default_dir(default_dir.clone());
        cfg.max_concurrent_downloads = 5;
        cfg.multi_connection_enabled = true;
        cfg.connections_per_download = 8;

        cfg.save(&config_path).unwrap();
        assert!(config_path.exists());

        let loaded = AppConfig::load_or_default(&config_path, PathBuf::from("/fallback"));
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn load_or_default_handles_corrupt_json() {
        let temp = tempfile::tempdir().unwrap();
        let config_path = temp.path().join("config.json");
        std::fs::write(&config_path, "{ not valid json ").unwrap();

        let default_dir = temp.path().join("downloads");
        let loaded = AppConfig::load_or_default(&config_path, default_dir.clone());
        assert_eq!(loaded, AppConfig::with_default_dir(default_dir));
    }

    #[test]
    fn partial_json_uses_field_defaults() {
        let temp = tempfile::tempdir().unwrap();
        let config_path = temp.path().join("config.json");
        std::fs::write(&config_path, r#"{"default_download_dir":"/custom/dl"}"#).unwrap();

        let loaded = AppConfig::load_or_default(&config_path, PathBuf::from("/fallback"));
        assert_eq!(loaded.default_download_dir, PathBuf::from("/custom/dl"));
        assert_eq!(loaded.max_concurrent_downloads, 3);
        assert_eq!(loaded.connect_timeout_secs, 30);
        assert_eq!(loaded.max_retries, 3);
        assert_eq!(loaded.retry_backoff_ms, 1000);
        assert!(!loaded.multi_connection_enabled);
        assert_eq!(loaded.connections_per_download, 4);
    }
}
