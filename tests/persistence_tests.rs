use std::path::PathBuf;

use chrono::Utc;
use tempfile::tempdir;
use url::Url;

use cna_dm::domain::{Download, DownloadId, DownloadState};
use cna_dm::persistence::{Database, DownloadRepository};

fn make_record(file_name: &str, state: DownloadState) -> Download {
    let now = Utc::now();
    Download {
        id: DownloadId::new(),
        url: Url::parse(&format!("https://example.com/{file_name}")).expect("valid url"),
        file_name: file_name.to_string(),
        file_name_custom: false,
        destination: PathBuf::from("/tmp/cna-dm-test"),
        total_bytes: Some(10_000),
        downloaded_bytes: 0,
        state,
        etag: None,
        last_modified: None,
        error_message: None,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn crud_persists_across_database_reopen() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("cna_dm.sqlite");

    let item = make_record("bundle.tar.gz", DownloadState::Queued);
    let item_id = item.id.clone();

    // Open, insert, update metadata & progress, then drop DB handle.
    {
        let db = Database::open(&db_path).expect("open db");
        let repo = DownloadRepository::new(db);

        repo.insert(&item).await.expect("insert");

        let fetched = repo
            .get_by_id(&item_id)
            .await
            .expect("get_by_id")
            .expect("record exists");
        assert_eq!(fetched.id, item_id);
        assert_eq!(fetched.file_name, "bundle.tar.gz");
        assert_eq!(fetched.state, DownloadState::Queued);

        repo.update_metadata(
            &item_id,
            Some(20_480),
            Some("\"etag-123\""),
            Some("Wed, 21 Oct 2015 07:28:00 GMT"),
        )
        .await
        .expect("update_metadata");

        repo.update_progress(&item_id, 8_192, Some(20_480))
            .await
            .expect("update_progress");

        repo.update_state(&item_id, DownloadState::Paused, None)
            .await
            .expect("update_state");
    }

    // Reopen SQLite file and verify persisted updates, then delete.
    {
        let db = Database::open(&db_path).expect("reopen db");
        let repo = DownloadRepository::new(db);

        let all = repo.list_all().await.expect("list_all");
        assert_eq!(all.len(), 1);

        let fetched = repo
            .get_by_id(&item_id)
            .await
            .expect("get_by_id after reopen")
            .expect("record exists after reopen");
        assert_eq!(fetched.total_bytes, Some(20_480));
        assert_eq!(fetched.downloaded_bytes, 8_192);
        assert_eq!(fetched.etag.as_deref(), Some("\"etag-123\""));
        assert_eq!(
            fetched.last_modified.as_deref(),
            Some("Wed, 21 Oct 2015 07:28:00 GMT")
        );
        assert_eq!(fetched.state, DownloadState::Paused);

        repo.delete(&item_id).await.expect("delete");
        assert!(
            repo.get_by_id(&item_id)
                .await
                .expect("get_by_id after delete")
                .is_none(),
            "deleted record should be absent"
        );
    }

    // Reopen again to confirm deletion persisted.
    {
        let db = Database::open(&db_path).expect("reopen db after delete");
        let repo = DownloadRepository::new(db);
        let all = repo.list_all().await.expect("list_all after delete");
        assert!(all.is_empty());
    }
}

#[tokio::test]
async fn recover_interrupted_transitions_active_states_to_paused_on_reopen() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("recovery.sqlite");

    let downloading = make_record("downloading.bin", DownloadState::Downloading);
    let preparing = make_record("preparing.bin", DownloadState::Preparing);
    let pausing = make_record("pausing.bin", DownloadState::Pausing);
    let retrying = make_record("retrying.bin", DownloadState::Retrying);
    let queued = make_record("queued.bin", DownloadState::Queued);
    let completed = make_record("completed.bin", DownloadState::Completed);

    {
        let db = Database::open(&db_path).expect("open db");
        let repo = DownloadRepository::new(db);

        for rec in [
            &downloading,
            &preparing,
            &pausing,
            &retrying,
            &queued,
            &completed,
        ] {
            repo.insert(rec).await.expect("insert record");
        }
    }

    // Reopen and run startup recovery.
    {
        let db = Database::open(&db_path).expect("reopen db");
        let repo = DownloadRepository::new(db);

        let recovered_count = repo
            .recover_interrupted()
            .await
            .expect("recover_interrupted");
        assert_eq!(recovered_count, 4);

        for active_id in [&downloading.id, &preparing.id, &pausing.id, &retrying.id] {
            let rec = repo
                .get_by_id(active_id)
                .await
                .expect("get active")
                .expect("active exists");
            assert_eq!(
                rec.state,
                DownloadState::Paused,
                "active state for {} should recover to Paused",
                rec.file_name
            );
        }

        let queued_rec = repo
            .get_by_id(&queued.id)
            .await
            .expect("get queued")
            .expect("queued exists");
        assert_eq!(queued_rec.state, DownloadState::Queued);

        let completed_rec = repo
            .get_by_id(&completed.id)
            .await
            .expect("get completed")
            .expect("completed exists");
        assert_eq!(completed_rec.state, DownloadState::Completed);
    }
}
