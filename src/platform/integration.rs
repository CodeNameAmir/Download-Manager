use std::path::{Path, PathBuf};

use crate::domain::errors::DomainError;

/// Opens a native folder picker dialog, optionally starting at `initial`.
pub fn pick_folder(initial: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new();
    if let Some(dir) = initial {
        if dir.exists() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog.pick_folder()
}

/// Opens a file with the OS default application without invoking a shell.
pub fn open_file(path: &Path) -> Result<(), DomainError> {
    if !path.exists() {
        return Err(DomainError::ValidationError(format!(
            "file does not exist: {}",
            path.display()
        )));
    }
    open::that_detached(path).map_err(|e| {
        DomainError::ValidationError(format!("failed to open file '{}': {e}", path.display()))
    })
}

/// Opens a folder in the OS file manager without invoking a shell.
pub fn open_folder(path: &Path) -> Result<(), DomainError> {
    if !path.exists() {
        return Err(DomainError::ValidationError(format!(
            "folder does not exist: {}",
            path.display()
        )));
    }
    open::that_detached(path).map_err(|e| {
        DomainError::ValidationError(format!("failed to open folder '{}': {e}", path.display()))
    })
}
