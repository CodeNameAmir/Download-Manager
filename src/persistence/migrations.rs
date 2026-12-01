//! Versioned SQLite schema migrations for CNA-DM.

use std::collections::HashSet;

use chrono::Utc;
use rusqlite::Connection;

use crate::domain::PersistenceError;

/// Definition of a single schema migration step.
struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

/// Ordered list of all schema migrations.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "create_downloads_table",
        sql: r#"
        CREATE TABLE IF NOT EXISTS downloads (
            id TEXT PRIMARY KEY,
            url TEXT NOT NULL,
            file_name TEXT NOT NULL,
            destination TEXT NOT NULL,
            total_bytes INTEGER,
            downloaded_bytes INTEGER NOT NULL DEFAULT 0,
            state TEXT NOT NULL,
            etag TEXT,
            last_modified TEXT,
            error_message TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_downloads_state ON downloads(state);
        CREATE INDEX IF NOT EXISTS idx_downloads_created_at ON downloads(created_at DESC);
    "#,
    },
    Migration {
        version: 2,
        name: "add_file_name_custom",
        sql: r#"
        ALTER TABLE downloads ADD COLUMN file_name_custom INTEGER NOT NULL DEFAULT 0;
    "#,
    },
];

/// Ensures the `schema_migrations` tracking table exists and applies any
/// pending migrations in ascending version order inside individual transactions.
pub fn run_migrations(conn: &mut Connection) -> Result<(), PersistenceError> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL
        );
        "#,
    )?;

    let applied = load_applied_versions(conn)?;

    for migration in MIGRATIONS {
        if applied.contains(&migration.version) {
            continue;
        }

        let tx = conn.transaction()?;
        tx.execute_batch(migration.sql).map_err(|e| {
            PersistenceError::Migration(format!(
                "migration v{} ({}) failed: {e}",
                migration.version, migration.name
            ))
        })?;

        let now = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![migration.version, now],
        )?;
        tx.commit()?;
    }

    Ok(())
}

/// Loads all already-applied migration version numbers from `schema_migrations`.
fn load_applied_versions(conn: &Connection) -> Result<HashSet<i64>, PersistenceError> {
    let mut stmt = conn.prepare("SELECT version FROM schema_migrations")?;
    let mut rows = stmt.query([])?;
    let mut versions = HashSet::new();

    while let Some(row) = rows.next()? {
        versions.insert(row.get(0)?);
    }

    Ok(versions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_apply_cleanly_on_fresh_database() {
        let mut conn = Connection::open_in_memory().expect("in-memory sqlite should open");
        run_migrations(&mut conn).expect("migrations should succeed");

        let version_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version = 1",
                [],
                |row| row.get(0),
            )
            .expect("schema_migrations query should succeed");
        assert_eq!(version_count, 1);

        let table_exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'downloads'",
                [],
                |row| row.get(0),
            )
            .expect("sqlite_master table query should succeed");
        assert_eq!(table_exists, 1);

        let index_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN ('idx_downloads_state', 'idx_downloads_created_at')",
                [],
                |row| row.get(0),
            )
            .expect("sqlite_master index query should succeed");
        assert_eq!(index_count, 2);

        let custom_column: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('downloads') WHERE name = 'file_name_custom'",
                [],
                |row| row.get(0),
            )
            .expect("pragma_table_info query should succeed");
        assert_eq!(custom_column, 1);
    }

    #[test]
    fn migrations_are_idempotent() {
        let mut conn = Connection::open_in_memory().expect("in-memory sqlite should open");
        run_migrations(&mut conn).expect("first migration run should succeed");
        run_migrations(&mut conn).expect("second migration run should succeed");

        let total_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("count query should succeed");
        assert_eq!(total_rows, MIGRATIONS.len() as i64);
    }
}
