//! SQLite persistence layer for CNA-DM.
//!
//! Provides thread-safe async access to an embedded SQLite database configured
//! with WAL mode, versioned schema migrations, and repository abstractions
//! for download records.

pub mod database;
pub mod download_repository;
pub mod migrations;

pub use database::Database;
pub use download_repository::DownloadRepository;
pub use migrations::run_migrations;
