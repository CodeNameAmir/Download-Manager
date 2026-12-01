use std::path::PathBuf;

use directories::{ProjectDirs, UserDirs};

/// Platform-appropriate application directories (XDG on Linux, AppData on Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirectories {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub default_download_dir: PathBuf,
}

impl AppDirectories {
    /// Resolves standard platform directories for CNA-DM with sensible fallbacks.
    pub fn new() -> Self {
        let project_dirs = ProjectDirs::from("com", "cna-dm", "cna-dm");
        let user_dirs = UserDirs::new();

        let fallback_base = user_dirs
            .as_ref()
            .map(|u| u.home_dir().join(".cna-dm"))
            .unwrap_or_else(|| std::env::temp_dir().join("cna-dm"));

        let config_dir = project_dirs
            .as_ref()
            .map(|p| p.config_dir().to_path_buf())
            .unwrap_or_else(|| fallback_base.join("config"));

        let data_dir = project_dirs
            .as_ref()
            .map(|p| p.data_dir().to_path_buf())
            .unwrap_or_else(|| fallback_base.join("data"));

        let default_download_dir = user_dirs
            .as_ref()
            .and_then(|u| u.download_dir().map(PathBuf::from))
            .or_else(|| user_dirs.as_ref().map(|u| u.home_dir().join("Downloads")))
            .unwrap_or_else(|| data_dir.join("downloads"));

        Self {
            config_dir,
            data_dir,
            default_download_dir,
        }
    }

    /// Returns the path to the SQLite database file.
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("cna-dm.db")
    }

    /// Returns the path to the JSON configuration file.
    pub fn config_path(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }

    /// Ensures that the configuration, data, and default download directories exist.
    pub fn ensure_dirs_exist(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.config_dir)?;
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.default_download_dir)?;
        Ok(())
    }
}

impl Default for AppDirectories {
    fn default() -> Self {
        Self::new()
    }
}
