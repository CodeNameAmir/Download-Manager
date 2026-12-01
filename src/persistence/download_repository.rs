//! Repository for persisting and querying `Download` records in SQLite.

use std::path::PathBuf;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use rusqlite::{params, Row};
use url::Url;

use crate::domain::{Download, DownloadId, DownloadState, PersistenceError};
use crate::persistence::database::Database;

const SELECT_COLUMNS: &str = "id, url, file_name, destination, total_bytes, downloaded_bytes, state, etag, last_modified, error_message, created_at, updated_at, file_name_custom";

/// Async repository encapsulating all SQLite operations for [`Download`] entities.
#[derive(Clone)]
pub struct DownloadRepository {
    db: Database,
}

impl DownloadRepository {
    /// Creates a new [`DownloadRepository`] backed by `db`.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Inserts a new download record into the `downloads` table.
    pub async fn insert(&self, download: &Download) -> Result<(), PersistenceError> {
        let id = download.id.0.clone();
        let url = download.url.to_string();
        let file_name = download.file_name.clone();
        let destination = download.destination.to_string_lossy().into_owned();
        let total_bytes = opt_u64_to_i64(download.total_bytes)?;
        let downloaded_bytes = u64_to_i64(download.downloaded_bytes)?;
        let state = download.state.as_str().to_owned();
        let etag = download.etag.clone();
        let last_modified = download.last_modified.clone();
        let error_message = download.error_message.clone();
        let created_at = download.created_at.to_rfc3339();
        let updated_at = download.updated_at.to_rfc3339();
        let file_name_custom = i64::from(download.file_name_custom);

        self.db
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO downloads (
                        id, url, file_name, destination, total_bytes, downloaded_bytes,
                        state, etag, last_modified, error_message, created_at, updated_at,
                        file_name_custom
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        id,
                        url,
                        file_name,
                        destination,
                        total_bytes,
                        downloaded_bytes,
                        state,
                        etag,
                        last_modified,
                        error_message,
                        created_at,
                        updated_at,
                        file_name_custom
                    ],
                )?;
                Ok(())
            })
            .await
    }

    /// Fetches a single download by its [`DownloadId`], returning `None` if absent.
    pub async fn get_by_id(&self, id: &DownloadId) -> Result<Option<Download>, PersistenceError> {
        let id = id.0.clone();

        self.db
            .call(move |conn| {
                let sql = format!("SELECT {SELECT_COLUMNS} FROM downloads WHERE id = ?1");
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query(params![id])?;

                match rows.next()? {
                    Some(row) => Ok(Some(row_to_download(row)?)),
                    None => Ok(None),
                }
            })
            .await
    }

    /// Lists all downloads ordered by `created_at DESC`.
    pub async fn list_all(&self) -> Result<Vec<Download>, PersistenceError> {
        self.db
            .call(move |conn| {
                let sql =
                    format!("SELECT {SELECT_COLUMNS} FROM downloads ORDER BY created_at DESC");
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query([])?;
                let mut downloads = Vec::new();

                while let Some(row) = rows.next()? {
                    downloads.push(row_to_download(row)?);
                }

                Ok(downloads)
            })
            .await
    }

    /// Updates a download's state, optional error message, and `updated_at` timestamp.
    pub async fn update_state(
        &self,
        id: &DownloadId,
        state: DownloadState,
        error_message: Option<&str>,
    ) -> Result<(), PersistenceError> {
        let id = id.0.clone();
        let state_str = state.as_str().to_owned();
        let error_message = error_message.map(str::to_owned);
        let updated_at = Utc::now().to_rfc3339();

        self.db
            .call(move |conn| {
                let affected = conn.execute(
                    "UPDATE downloads SET state = ?1, error_message = ?2, updated_at = ?3 WHERE id = ?4",
                    params![state_str, error_message, updated_at, id],
                )?;

                if affected == 0 {
                    return Err(PersistenceError::NotFound(id));
                }

                Ok(())
            })
            .await
    }

    /// Updates a download's byte progress and `updated_at` timestamp.
    pub async fn update_progress(
        &self,
        id: &DownloadId,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    ) -> Result<(), PersistenceError> {
        let id = id.0.clone();
        let downloaded_bytes = u64_to_i64(downloaded_bytes)?;
        let total_bytes = opt_u64_to_i64(total_bytes)?;
        let updated_at = Utc::now().to_rfc3339();

        self.db
            .call(move |conn| {
                let affected = conn.execute(
                    "UPDATE downloads SET downloaded_bytes = ?1, total_bytes = ?2, updated_at = ?3 WHERE id = ?4",
                    params![downloaded_bytes, total_bytes, updated_at, id],
                )?;

                if affected == 0 {
                    return Err(PersistenceError::NotFound(id));
                }

                Ok(())
            })
            .await
    }

    /// Updates HTTP metadata (`total_bytes`, `etag`, `last_modified`) and `updated_at`.
    pub async fn update_metadata(
        &self,
        id: &DownloadId,
        total_bytes: Option<u64>,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<(), PersistenceError> {
        let id = id.0.clone();
        let total_bytes = opt_u64_to_i64(total_bytes)?;
        let etag = etag.map(str::to_owned);
        let last_modified = last_modified.map(str::to_owned);
        let updated_at = Utc::now().to_rfc3339();

        self.db
            .call(move |conn| {
                let affected = conn.execute(
                    "UPDATE downloads SET total_bytes = ?1, etag = ?2, last_modified = ?3, updated_at = ?4 WHERE id = ?5",
                    params![total_bytes, etag, last_modified, updated_at, id],
                )?;

                if affected == 0 {
                    return Err(PersistenceError::NotFound(id));
                }

                Ok(())
            })
            .await
    }

    /// Deletes a download record by its [`DownloadId`].
    pub async fn delete(&self, id: &DownloadId) -> Result<(), PersistenceError> {
        let id = id.0.clone();

        self.db
            .call(move |conn| {
                let affected = conn.execute("DELETE FROM downloads WHERE id = ?1", params![id])?;

                if affected == 0 {
                    return Err(PersistenceError::NotFound(id));
                }

                Ok(())
            })
            .await
    }

    /// Transitions any downloads left in active transient states (`Preparing`,
    /// `Downloading`, `Pausing`, or `Retrying`) to `Paused` on startup so
    /// interrupted downloads can be safely resumed.
    pub async fn recover_interrupted(&self) -> Result<usize, PersistenceError> {
        let paused = DownloadState::Paused.as_str().to_owned();
        let preparing = DownloadState::Preparing.as_str().to_owned();
        let downloading = DownloadState::Downloading.as_str().to_owned();
        let pausing = DownloadState::Pausing.as_str().to_owned();
        let retrying = DownloadState::Retrying.as_str().to_owned();
        let updated_at = Utc::now().to_rfc3339();

        self.db
            .call(move |conn| {
                let affected = conn.execute(
                    "UPDATE downloads SET state = ?1, updated_at = ?2 WHERE state IN (?3, ?4, ?5, ?6)",
                    params![paused, updated_at, preparing, downloading, pausing, retrying],
                )?;
                Ok(affected)
            })
            .await
    }

    /// Updates the persisted `file_name` for a download (e.g. from `Content-Disposition`).
    pub async fn update_file_name(
        &self,
        id: &DownloadId,
        file_name: &str,
    ) -> Result<(), PersistenceError> {
        let id = id.0.clone();
        let file_name = file_name.to_owned();
        let updated_at = Utc::now().to_rfc3339();

        self.db
            .call(move |conn| {
                let affected = conn.execute(
                    "UPDATE downloads SET file_name = ?1, updated_at = ?2 WHERE id = ?3",
                    params![file_name, updated_at, id],
                )?;
                if affected == 0 {
                    return Err(PersistenceError::NotFound(id));
                }
                Ok(())
            })
            .await
    }

    /// Deletes all download records matching the given `state` and returns the removed count.
    pub async fn delete_by_state(&self, state: DownloadState) -> Result<usize, PersistenceError> {
        let state_str = state.as_str().to_owned();

        self.db
            .call(move |conn| {
                let affected =
                    conn.execute("DELETE FROM downloads WHERE state = ?1", params![state_str])?;
                Ok(affected)
            })
            .await
    }
}

fn row_to_download(row: &Row<'_>) -> Result<Download, PersistenceError> {
    let id: String = row.get(0)?;
    let url_str: String = row.get(1)?;
    let file_name: String = row.get(2)?;
    let dest_str: String = row.get(3)?;
    let total_bytes_raw: Option<i64> = row.get(4)?;
    let downloaded_bytes_raw: i64 = row.get(5)?;
    let state_str: String = row.get(6)?;
    let etag: Option<String> = row.get(7)?;
    let last_modified: Option<String> = row.get(8)?;
    let error_message: Option<String> = row.get(9)?;
    let created_at_str: String = row.get(10)?;
    let updated_at_str: String = row.get(11)?;
    let file_name_custom: bool = row.get(12)?;

    let url = Url::parse(&url_str)
        .map_err(|e| PersistenceError::InvalidState(format!("invalid url '{url_str}': {e}")))?;
    let total_bytes = opt_i64_to_u64(total_bytes_raw)?;
    let downloaded_bytes = i64_to_u64(downloaded_bytes_raw)?;
    let state = DownloadState::from_str(&state_str).map_err(|e| {
        PersistenceError::InvalidState(format!("invalid download state '{state_str}': {e}"))
    })?;
    let created_at = parse_timestamp(&created_at_str)?;
    let updated_at = parse_timestamp(&updated_at_str)?;

    Ok(Download {
        id: DownloadId(id),
        url,
        file_name,
        file_name_custom,
        destination: PathBuf::from(dest_str),
        total_bytes,
        downloaded_bytes,
        state,
        etag,
        last_modified,
        error_message,
        created_at,
        updated_at,
    })
}

fn u64_to_i64(value: u64) -> Result<i64, PersistenceError> {
    i64::try_from(value).map_err(|e| {
        PersistenceError::InvalidState(format!("byte count {value} exceeds i64 range: {e}"))
    })
}

fn opt_u64_to_i64(value: Option<u64>) -> Result<Option<i64>, PersistenceError> {
    value.map(u64_to_i64).transpose()
}

fn i64_to_u64(value: i64) -> Result<u64, PersistenceError> {
    u64::try_from(value).map_err(|e| {
        PersistenceError::InvalidState(format!("negative byte count {value} in database: {e}"))
    })
}

fn opt_i64_to_u64(value: Option<i64>) -> Result<Option<u64>, PersistenceError> {
    value.map(i64_to_u64).transpose()
}

fn parse_timestamp(raw: &str) -> Result<DateTime<Utc>, PersistenceError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| PersistenceError::InvalidState(format!("invalid timestamp '{raw}': {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn sample_download(id: &str, state: DownloadState, created_offset_secs: i64) -> Download {
        let base = Utc::now() + Duration::seconds(created_offset_secs);
        Download {
            id: DownloadId(id.to_owned()),
            url: Url::parse("https://example.com/archive.tar.gz").expect("valid url"),
            file_name: "archive.tar.gz".to_owned(),
            file_name_custom: true,
            destination: PathBuf::from("/tmp/archive.tar.gz"),
            total_bytes: Some(1_024),
            downloaded_bytes: 256,
            state,
            etag: Some("\"abc123\"".to_owned()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_owned()),
            error_message: None,
            created_at: base,
            updated_at: base,
        }
    }

    async fn setup_repo() -> DownloadRepository {
        let db = Database::open_in_memory().expect("in-memory db should initialize");
        DownloadRepository::new(db)
    }

    #[tokio::test]
    async fn insert_and_get_by_id_roundtrip() {
        let repo = setup_repo().await;
        let dl = sample_download("dl-1", DownloadState::Queued, 0);

        repo.insert(&dl).await.expect("insert should succeed");

        let fetched = repo
            .get_by_id(&dl.id)
            .await
            .expect("get_by_id should succeed")
            .expect("download should exist");

        assert_eq!(fetched.id, dl.id);
        assert_eq!(fetched.url, dl.url);
        assert_eq!(fetched.file_name, dl.file_name);
        assert_eq!(fetched.file_name_custom, dl.file_name_custom);
        assert_eq!(fetched.destination, dl.destination);
        assert_eq!(fetched.total_bytes, dl.total_bytes);
        assert_eq!(fetched.downloaded_bytes, dl.downloaded_bytes);
        assert_eq!(fetched.state, dl.state);
        assert_eq!(fetched.etag, dl.etag);
        assert_eq!(fetched.last_modified, dl.last_modified);
        assert_eq!(fetched.error_message, None);
    }

    #[tokio::test]
    async fn get_by_id_returns_none_for_missing_record() {
        let repo = setup_repo().await;
        let missing = repo
            .get_by_id(&DownloadId("does-not-exist".to_owned()))
            .await
            .expect("query should succeed");
        assert!(missing.is_none());
    }

    #[tokio::test]
    async fn list_all_orders_by_created_at_desc() {
        let repo = setup_repo().await;
        let older = sample_download("dl-older", DownloadState::Completed, -60);
        let newer = sample_download("dl-newer", DownloadState::Queued, 60);

        repo.insert(&older).await.expect("insert older");
        repo.insert(&newer).await.expect("insert newer");

        let all = repo.list_all().await.expect("list_all should succeed");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id.0, "dl-newer");
        assert_eq!(all[1].id.0, "dl-older");
    }

    #[tokio::test]
    async fn update_state_progress_and_metadata() {
        let repo = setup_repo().await;
        let dl = sample_download("dl-update", DownloadState::Queued, 0);
        repo.insert(&dl).await.expect("insert");

        repo.update_metadata(
            &dl.id,
            Some(2_048),
            Some("\"etag-2\""),
            Some("Thu, 22 Oct 2015 07:28:00 GMT"),
        )
        .await
        .expect("update_metadata");
        repo.update_progress(&dl.id, 1_024, Some(2_048))
            .await
            .expect("update_progress");
        repo.update_state(&dl.id, DownloadState::Failed, Some("network timeout"))
            .await
            .expect("update_state");

        let updated = repo
            .get_by_id(&dl.id)
            .await
            .expect("get_by_id")
            .expect("record exists");

        assert_eq!(updated.total_bytes, Some(2_048));
        assert_eq!(updated.downloaded_bytes, 1_024);
        assert_eq!(updated.etag.as_deref(), Some("\"etag-2\""));
        assert_eq!(
            updated.last_modified.as_deref(),
            Some("Thu, 22 Oct 2015 07:28:00 GMT")
        );
        assert_eq!(updated.state, DownloadState::Failed);
        assert_eq!(updated.error_message.as_deref(), Some("network timeout"));
    }

    #[tokio::test]
    async fn update_and_delete_missing_id_return_not_found() {
        let repo = setup_repo().await;
        let missing = DownloadId("missing".to_owned());

        let err_state = repo
            .update_state(&missing, DownloadState::Paused, None)
            .await
            .expect_err("should fail for missing id");
        assert!(matches!(err_state, PersistenceError::NotFound(_)));

        let err_progress = repo
            .update_progress(&missing, 10, None)
            .await
            .expect_err("should fail for missing id");
        assert!(matches!(err_progress, PersistenceError::NotFound(_)));

        let err_meta = repo
            .update_metadata(&missing, None, None, None)
            .await
            .expect_err("should fail for missing id");
        assert!(matches!(err_meta, PersistenceError::NotFound(_)));

        let err_del = repo
            .delete(&missing)
            .await
            .expect_err("should fail for missing id");
        assert!(matches!(err_del, PersistenceError::NotFound(_)));
    }

    #[tokio::test]
    async fn delete_removes_existing_record() {
        let repo = setup_repo().await;
        let dl = sample_download("dl-del", DownloadState::Queued, 0);
        repo.insert(&dl).await.expect("insert");

        repo.delete(&dl.id).await.expect("delete should succeed");
        let fetched = repo.get_by_id(&dl.id).await.expect("get_by_id");
        assert!(fetched.is_none());
    }

    #[tokio::test]
    async fn recover_interrupted_transitions_active_states_to_paused() {
        let repo = setup_repo().await;

        let active_states = [
            ("dl-prep", DownloadState::Preparing),
            ("dl-down", DownloadState::Downloading),
            ("dl-pausing", DownloadState::Pausing),
            ("dl-retry", DownloadState::Retrying),
        ];
        let untouched_states = [
            ("dl-queued", DownloadState::Queued),
            ("dl-paused", DownloadState::Paused),
            ("dl-done", DownloadState::Completed),
            ("dl-fail", DownloadState::Failed),
            ("dl-cancel", DownloadState::Cancelled),
        ];

        for (id, state) in active_states.iter().chain(untouched_states.iter()) {
            let dl = sample_download(id, *state, 0);
            repo.insert(&dl).await.expect("insert");
        }

        let recovered = repo
            .recover_interrupted()
            .await
            .expect("recover_interrupted should succeed");
        assert_eq!(recovered, 4);

        for (id, _) in &active_states {
            let dl = repo
                .get_by_id(&DownloadId((*id).to_owned()))
                .await
                .expect("get_by_id")
                .expect("exists");
            assert_eq!(dl.state, DownloadState::Paused);
        }

        for (id, expected) in &untouched_states {
            let dl = repo
                .get_by_id(&DownloadId((*id).to_owned()))
                .await
                .expect("get_by_id")
                .expect("exists");
            assert_eq!(dl.state, *expected);
        }
    }
}
