//! Thread-safe SQLite database wrapper for async execution.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;

use crate::domain::PersistenceError;
use crate::persistence::migrations::run_migrations;

const BUSY_TIMEOUT_MS: u64 = 5_000;

/// Cloneable handle to a SQLite database connection.
///
/// Uses a `std::sync::Mutex` paired with `tokio::task::spawn_blocking` in
/// [`Database::call`] so synchronous SQLite operations never block Tokio
/// async worker threads or the Slint UI thread.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    /// Opens (or creates) a SQLite database at `path`, configures WAL mode and
    /// busy timeout, and runs all pending schema migrations.
    pub fn open(path: &Path) -> Result<Self, PersistenceError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    PersistenceError::Migration(format!(
                        "failed to create database directory '{}': {e}",
                        parent.display()
                    ))
                })?;
            }
        }

        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::configure_and_migrate(&mut conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Opens an isolated in-memory SQLite database and runs all migrations.
    ///
    /// Intended for unit and integration tests.
    pub fn open_in_memory() -> Result<Self, PersistenceError> {
        let mut conn = Connection::open_in_memory()?;
        Self::configure_and_migrate(&mut conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Executes a synchronous database closure on Tokio's blocking thread pool.
    pub async fn call<F, T>(&self, f: F) -> Result<T, PersistenceError>
    where
        F: FnOnce(&mut Connection) -> Result<T, PersistenceError> + Send + 'static,
        T: Send + 'static,
    {
        let conn = Arc::clone(&self.conn);

        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().map_err(|e| {
                PersistenceError::Migration(format!("database mutex poisoned: {e}"))
            })?;
            f(&mut guard)
        })
        .await
        .map_err(|e| PersistenceError::Migration(format!("database task join error: {e}")))?
    }

    fn configure_and_migrate(conn: &mut Connection) -> Result<(), PersistenceError> {
        conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        run_migrations(conn)?;
        Ok(())
    }
}
