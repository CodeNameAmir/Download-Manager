mod common;

use std::time::Duration;

use tempfile::tempdir;
use tokio::sync::mpsc;

use cna_dm::domain::DownloadState;
use cna_dm::engine::downloader::{run_download, DownloadControl, DownloadEvent};
use cna_dm::engine::http_client::build_http_client;
use cna_dm::engine::retry::RetryPolicy;
use cna_dm::engine::scheduler::DownloadScheduler;

use common::{
    collect_events_until_stopped, make_download, sample_bytes, RouteBehavior, TestServer,
};

#[tokio::test]
async fn content_disposition_filename_is_adopted_for_fresh_downloads() {
    let server = TestServer::start().await;
    let payload = sample_bytes(32 * 1024);
    server.set_route(
        "/download.php",
        RouteBehavior::FileWithDisposition {
            data: payload.clone(),
            disposition: "attachment; filename=\"report-2026.pdf\"".to_string(),
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/download.php"), dir.path(), "download.php");
    let old_final_path = download.file_path();
    let old_part_path = download.part_file_path();
    let resolved_path = dir.path().join("report-2026.pdf");

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    let control = DownloadControl::new();

    run_download(download, client, RetryPolicy::new(1, 10), control, tx).await;

    let events = collect_events_until_stopped(&mut rx, Duration::from_secs(5)).await;
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::FileNameResolved { file_name, .. } if file_name == "report-2026.pdf"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    assert!(!old_final_path.exists());
    assert!(!old_part_path.exists());
    assert!(
        resolved_path.exists(),
        "final file should use the suggested name"
    );
    let written = tokio::fs::read(&resolved_path)
        .await
        .expect("read resolved file");
    assert_eq!(written, payload);
}

#[tokio::test]
async fn successful_download_writes_final_file_and_removes_part() {
    let server = TestServer::start().await;
    let payload = sample_bytes(64 * 1024);
    server.set_route(
        "/archive.bin",
        RouteBehavior::File {
            data: payload.clone(),
            etag: Some("\"v1\"".to_string()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
            accept_ranges: true,
            chunk_size: 8192,
            chunk_delay: None,
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/archive.bin"), dir.path(), "archive.bin");
    let final_path = download.file_path();
    let part_path = download.part_file_path();

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    let control = DownloadControl::new();

    run_download(download, client, RetryPolicy::new(2, 10), control, tx).await;

    let events = collect_events_until_stopped(&mut rx, Duration::from_secs(5)).await;
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::Completed { total_bytes, .. } if *total_bytes == payload.len() as u64
    )));

    assert!(!part_path.exists(), ".part file should be removed");
    assert!(final_path.exists(), "final file should exist");
    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written, payload);
}

#[tokio::test]
async fn scheduler_executes_download_to_completion() {
    let server = TestServer::start().await;
    let payload = sample_bytes(16 * 1024);
    server.set_route(
        "/scheduled.bin",
        RouteBehavior::File {
            data: payload.clone(),
            etag: Some("\"sched-1\"".to_string()),
            last_modified: None,
            accept_ranges: true,
            chunk_size: 4096,
            chunk_delay: None,
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/scheduled.bin"), dir.path(), "scheduled.bin");
    let final_path = download.file_path();

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    let scheduler = DownloadScheduler::new(2, client, RetryPolicy::new(1, 10), tx);

    assert!(scheduler.enqueue(download));

    let events = collect_events_until_stopped(&mut rx, Duration::from_secs(5)).await;
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written, payload);
}

#[tokio::test]
async fn redirect_302_follows_to_final_payload() {
    let server = TestServer::start().await;
    let payload = sample_bytes(24 * 1024);
    server.set_route(
        "/redirect",
        RouteBehavior::Redirect {
            status: 302,
            location: server.url("/final.bin"),
        },
    );
    server.set_route(
        "/final.bin",
        RouteBehavior::File {
            data: payload.clone(),
            etag: Some("\"final-1\"".to_string()),
            last_modified: None,
            accept_ranges: true,
            chunk_size: 8192,
            chunk_delay: None,
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/redirect"), dir.path(), "final.bin");
    let final_path = download.file_path();

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    run_download(
        download,
        client,
        RetryPolicy::new(1, 10),
        DownloadControl::new(),
        tx,
    )
    .await;

    let events = collect_events_until_stopped(&mut rx, Duration::from_secs(5)).await;
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written, payload);
    assert_eq!(server.request_count("/redirect"), 1);
    assert_eq!(server.request_count("/final.bin"), 1);
}

#[tokio::test]
async fn unknown_content_length_downloads_until_eof() {
    let server = TestServer::start().await;
    let payload = sample_bytes(32 * 1024 + 123);
    server.set_route(
        "/stream.bin",
        RouteBehavior::UnknownLength {
            data: payload.clone(),
            chunk_size: 4096,
            chunk_delay: None,
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/stream.bin"), dir.path(), "stream.bin");
    let final_path = download.file_path();
    let part_path = download.part_file_path();

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    run_download(
        download,
        client,
        RetryPolicy::new(1, 10),
        DownloadControl::new(),
        tx,
    )
    .await;

    let events = collect_events_until_stopped(&mut rx, Duration::from_secs(5)).await;
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::MetadataDiscovered {
            total_bytes: None,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    assert!(!part_path.exists());
    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written, payload);
}

#[tokio::test]
async fn http_404_fails_immediately_without_retrying() {
    let server = TestServer::start().await;
    server.set_route(
        "/missing.bin",
        RouteBehavior::Status {
            code: 404,
            reason: "Not Found".to_string(),
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/missing.bin"), dir.path(), "missing.bin");

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    run_download(
        download,
        client,
        RetryPolicy::new(3, 10),
        DownloadControl::new(),
        tx,
    )
    .await;

    let events = collect_events_until_stopped(&mut rx, Duration::from_secs(5)).await;
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Failed,
            ..
        }
    )));
    assert!(
        !events.iter().any(|e| matches!(
            e,
            DownloadEvent::StateChanged {
                state: DownloadState::Retrying,
                ..
            }
        )),
        "404 should not trigger retries"
    );
    assert_eq!(server.request_count("/missing.bin"), 1);
}

#[tokio::test]
async fn http_500_retries_and_succeeds_when_server_recovers() {
    let server = TestServer::start().await;
    let payload = sample_bytes(12 * 1024);
    server.set_route(
        "/flaky.bin",
        RouteBehavior::FailThenSucceed {
            remaining_failures: 2,
            failure_code: 500,
            data: payload.clone(),
            etag: Some("\"flaky-1\"".to_string()),
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/flaky.bin"), dir.path(), "flaky.bin");
    let final_path = download.file_path();

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    run_download(
        download,
        client,
        RetryPolicy::new(3, 15),
        DownloadControl::new(),
        tx,
    )
    .await;

    let events = collect_events_until_stopped(&mut rx, Duration::from_secs(5)).await;
    let retry_count = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                DownloadEvent::StateChanged {
                    state: DownloadState::Retrying,
                    ..
                }
            )
        })
        .count();
    assert_eq!(retry_count, 2);
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written, payload);
    assert_eq!(server.request_count("/flaky.bin"), 3);
}

#[tokio::test]
async fn cancellation_removes_part_file_and_emits_cancelled() {
    let server = TestServer::start().await;
    let payload = sample_bytes(64 * 1024);
    server.set_route(
        "/slow.bin",
        RouteBehavior::File {
            data: payload,
            etag: Some("\"slow-1\"".to_string()),
            last_modified: None,
            accept_ranges: true,
            chunk_size: 4096,
            chunk_delay: Some(Duration::from_millis(25)),
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/slow.bin"), dir.path(), "slow.bin");
    let final_path = download.file_path();
    let part_path = download.part_file_path();

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    let control = DownloadControl::new();
    let cancel_handle = control.clone();

    let task = tokio::spawn(async move {
        run_download(download, client, RetryPolicy::new(0, 10), control, tx).await;
    });

    // Wait until download enters Downloading state (so .part file has been created).
    let deadline = tokio::time::sleep(Duration::from_secs(5));
    tokio::pin!(deadline);
    let mut saw_downloading = false;
    let mut events = Vec::new();
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            maybe_ev = rx.recv() => {
                let Some(ev) = maybe_ev else { break; };
                if matches!(ev, DownloadEvent::StateChanged { state: DownloadState::Downloading, .. }) {
                    saw_downloading = true;
                    events.push(ev);
                    break;
                }
                events.push(ev);
            }
        }
    }
    assert!(saw_downloading, "expected Downloading state before cancel");

    // Allow at least one chunk to be written, then cancel.
    tokio::time::sleep(Duration::from_millis(40)).await;
    cancel_handle.request_cancel();

    let rest = collect_events_until_stopped(&mut rx, Duration::from_secs(5)).await;
    events.extend(rest);
    task.await.expect("download task join");

    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Cancelled,
            ..
        }
    )));
    assert!(!part_path.exists(), ".part file must be removed on cancel");
    assert!(!final_path.exists(), "final file must not exist on cancel");
}

#[tokio::test]
async fn multi_connection_segmented_download_completes_accurately() {
    use cna_dm::engine::{run_download_with_options, MultiConnectionOptions, MIN_SEGMENTED_SIZE};

    let server = TestServer::start().await;
    let payload = sample_bytes((MIN_SEGMENTED_SIZE as usize) + 123_456);
    server.set_route(
        "/segmented.bin",
        RouteBehavior::File {
            data: payload.clone(),
            etag: Some("\"seg-1\"".to_string()),
            last_modified: None,
            accept_ranges: true,
            chunk_size: 64 * 1024,
            chunk_delay: None,
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/segmented.bin"), dir.path(), "segmented.bin");
    let final_path = download.file_path();

    let client = build_http_client(10).expect("http client");
    let (tx, mut rx) = mpsc::channel(64);
    run_download_with_options(
        download,
        client,
        RetryPolicy::new(1, 20),
        MultiConnectionOptions {
            enabled: true,
            connections: 4,
        },
        DownloadControl::new(),
        tx,
    )
    .await;

    let events = collect_events_until_stopped(&mut rx, Duration::from_secs(10)).await;
    assert!(events.iter().any(|e| matches!(
        e,
        DownloadEvent::Completed { total_bytes, .. } if *total_bytes == payload.len() as u64
    )));

    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written.len(), payload.len());
    assert_eq!(written, payload);

    // 1 HEAD probe + 4 ranged GET segments
    let reqs = server.requests_for("/segmented.bin");
    let ranged_gets = reqs
        .iter()
        .filter(|r| r.method == "GET" && r.headers.contains_key("range"))
        .count();
    assert_eq!(ranged_gets, 4);
}
