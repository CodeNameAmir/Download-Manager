mod common;

use std::time::Duration;

use tempfile::tempdir;
use tokio::sync::mpsc;

use cna_dm::domain::DownloadState;
use cna_dm::engine::downloader::{run_download, DownloadControl, DownloadEvent};
use cna_dm::engine::http_client::build_http_client;
use cna_dm::engine::retry::RetryPolicy;

use common::{
    collect_events_until_stopped, make_download, sample_bytes, RouteBehavior, TestServer,
};

#[tokio::test]
async fn mid_stream_disconnect_preserves_part_and_resumes_with_range() {
    let server = TestServer::start().await;
    let payload = sample_bytes(64 * 1024);
    let cutoff = 20_000usize;

    server.set_route(
        "/resume-disconnect.bin",
        RouteBehavior::DisconnectAfter {
            disconnect_after_bytes: cutoff,
            remaining_disconnects: 1,
            data: payload.clone(),
            etag: Some("\"disc-v1\"".to_string()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
            accept_ranges: true,
        },
    );

    let dir = tempdir().expect("tempdir");
    let mut download = make_download(
        &server.url("/resume-disconnect.bin"),
        dir.path(),
        "resume-disconnect.bin",
    );
    let part_path = download.part_file_path();
    let final_path = download.file_path();

    let client = build_http_client(10).expect("http client");

    // First run with 0 retries so mid-stream disconnect stops and preserves .part.
    let (tx1, mut rx1) = mpsc::channel(64);
    run_download(
        download.clone(),
        client.clone(),
        RetryPolicy::new(0, 10),
        DownloadControl::new(),
        tx1,
    )
    .await;

    let events1 = collect_events_until_stopped(&mut rx1, Duration::from_secs(5)).await;
    assert!(events1.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Failed,
            ..
        }
    )));

    for ev in &events1 {
        if let DownloadEvent::MetadataDiscovered {
            total_bytes,
            etag,
            last_modified,
            ..
        } = ev
        {
            download.total_bytes = *total_bytes;
            download.etag = etag.clone();
            download.last_modified = last_modified.clone();
        }
    }

    assert!(
        part_path.exists(),
        ".part file must be preserved after disconnect"
    );
    let part_len = tokio::fs::metadata(&part_path)
        .await
        .expect("part metadata")
        .len();
    assert!(
        part_len > 0 && part_len < payload.len() as u64,
        "expected partial file between 0 and {}, got {}",
        payload.len(),
        part_len
    );

    // Second run resumes from the preserved .part file using Range.
    let (tx2, mut rx2) = mpsc::channel(64);
    run_download(
        download,
        client,
        RetryPolicy::new(1, 10),
        DownloadControl::new(),
        tx2,
    )
    .await;

    let events2 = collect_events_until_stopped(&mut rx2, Duration::from_secs(5)).await;
    assert!(events2.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    let expected_range = format!("bytes={part_len}-");
    let recorded = server.requests_for("/resume-disconnect.bin");
    assert!(
        recorded.iter().any(|r| {
            r.method.eq_ignore_ascii_case("GET")
                && r.headers.get("range").map(String::as_str) == Some(expected_range.as_str())
        }),
        "expected GET with Range: {expected_range}, got: {recorded:?}"
    );

    assert!(!part_path.exists());
    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written, payload);
}

#[tokio::test]
async fn pause_and_resume_completes_payload_via_range() {
    let server = TestServer::start().await;
    let payload = sample_bytes(64 * 1024);

    server.set_route(
        "/pausable.bin",
        RouteBehavior::File {
            data: payload.clone(),
            etag: Some("\"pause-v1\"".to_string()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
            accept_ranges: true,
            chunk_size: 4096,
            chunk_delay: Some(Duration::from_millis(20)),
        },
    );

    let dir = tempdir().expect("tempdir");
    let mut download = make_download(&server.url("/pausable.bin"), dir.path(), "pausable.bin");
    let part_path = download.part_file_path();
    let final_path = download.file_path();

    let client = build_http_client(10).expect("http client");
    let (tx1, mut rx1) = mpsc::channel(64);
    let control = DownloadControl::new();
    let pause_handle = control.clone();

    let dl_clone = download.clone();
    let client_clone = client.clone();
    let task = tokio::spawn(async move {
        run_download(
            dl_clone,
            client_clone,
            RetryPolicy::new(0, 10),
            control,
            tx1,
        )
        .await;
    });

    // Wait for Downloading state, let a couple chunks arrive, then pause.
    let mut events1 = Vec::new();
    let deadline = tokio::time::sleep(Duration::from_secs(5));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            maybe_ev = rx1.recv() => {
                let Some(ev) = maybe_ev else { break; };
                let is_downloading = matches!(ev, DownloadEvent::StateChanged { state: DownloadState::Downloading, .. });
                events1.push(ev);
                if is_downloading {
                    break;
                }
            }
        }
    }

    tokio::time::sleep(Duration::from_millis(60)).await;
    pause_handle.request_pause();
    events1.extend(collect_events_until_stopped(&mut rx1, Duration::from_secs(5)).await);
    task.await.expect("join first run");

    assert!(events1.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Paused,
            ..
        }
    )));

    for ev in &events1 {
        if let DownloadEvent::MetadataDiscovered {
            total_bytes,
            etag,
            last_modified,
            ..
        } = ev
        {
            download.total_bytes = *total_bytes;
            download.etag = etag.clone();
            download.last_modified = last_modified.clone();
        }
    }

    assert!(part_path.exists(), ".part file must be preserved on pause");
    let part_len = tokio::fs::metadata(&part_path)
        .await
        .expect("part metadata")
        .len();
    assert!(part_len > 0 && part_len < payload.len() as u64);

    // Speed up server for resume.
    server.set_route(
        "/pausable.bin",
        RouteBehavior::File {
            data: payload.clone(),
            etag: Some("\"pause-v1\"".to_string()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
            accept_ranges: true,
            chunk_size: 16384,
            chunk_delay: None,
        },
    );

    let (tx2, mut rx2) = mpsc::channel(64);
    run_download(
        download,
        client,
        RetryPolicy::new(1, 10),
        DownloadControl::new(),
        tx2,
    )
    .await;

    let events2 = collect_events_until_stopped(&mut rx2, Duration::from_secs(5)).await;
    assert!(events2.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    let expected_range = format!("bytes={part_len}-");
    let recorded = server.requests_for("/pausable.bin");
    assert!(
        recorded.iter().any(|r| {
            r.method.eq_ignore_ascii_case("GET")
                && r.headers.get("range").map(String::as_str) == Some(expected_range.as_str())
        }),
        "expected GET with Range: {expected_range}"
    );

    assert!(!part_path.exists());
    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written, payload);
}

#[tokio::test]
async fn server_without_range_support_restarts_from_zero_without_corruption() {
    let server = TestServer::start().await;
    let payload = sample_bytes(48 * 1024);
    let cutoff = 16_384usize;

    server.set_route(
        "/no-ranges.bin",
        RouteBehavior::DisconnectAfter {
            disconnect_after_bytes: cutoff,
            remaining_disconnects: 1,
            data: payload.clone(),
            etag: Some("\"no-range-v1\"".to_string()),
            last_modified: None,
            accept_ranges: false,
        },
    );

    let dir = tempdir().expect("tempdir");
    let download = make_download(&server.url("/no-ranges.bin"), dir.path(), "no-ranges.bin");
    let part_path = download.part_file_path();
    let final_path = download.file_path();

    let client = build_http_client(10).expect("http client");

    // First attempt disconnects mid-stream, leaving partial .part file.
    let (tx1, mut rx1) = mpsc::channel(64);
    run_download(
        download.clone(),
        client.clone(),
        RetryPolicy::new(0, 10),
        DownloadControl::new(),
        tx1,
    )
    .await;
    let _ = collect_events_until_stopped(&mut rx1, Duration::from_secs(5)).await;
    assert!(part_path.exists());

    // Second attempt probes Accept-Ranges: none -> restarts from 0 cleanly.
    let (tx2, mut rx2) = mpsc::channel(64);
    run_download(
        download,
        client,
        RetryPolicy::new(1, 10),
        DownloadControl::new(),
        tx2,
    )
    .await;
    let events2 = collect_events_until_stopped(&mut rx2, Duration::from_secs(5)).await;
    assert!(events2.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    assert!(!part_path.exists());
    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written.len(), payload.len());
    assert_eq!(written, payload);
}

#[tokio::test]
async fn resource_changed_etag_restarts_from_zero_and_writes_new_payload() {
    let server = TestServer::start().await;
    let old_payload = sample_bytes(48 * 1024);
    let new_payload: Vec<u8> = vec![0xAB; 30 * 1024];

    server.set_route(
        "/changing.bin",
        RouteBehavior::DisconnectAfter {
            disconnect_after_bytes: 12_000,
            remaining_disconnects: 1,
            data: old_payload,
            etag: Some("\"etag-v1\"".to_string()),
            last_modified: None,
            accept_ranges: true,
        },
    );

    let dir = tempdir().expect("tempdir");
    let mut download = make_download(&server.url("/changing.bin"), dir.path(), "changing.bin");
    let part_path = download.part_file_path();
    let final_path = download.file_path();

    let client = build_http_client(10).expect("http client");

    let (tx1, mut rx1) = mpsc::channel(64);
    run_download(
        download.clone(),
        client.clone(),
        RetryPolicy::new(0, 10),
        DownloadControl::new(),
        tx1,
    )
    .await;
    let events1 = collect_events_until_stopped(&mut rx1, Duration::from_secs(5)).await;

    for ev in &events1 {
        if let DownloadEvent::MetadataDiscovered {
            total_bytes,
            etag,
            last_modified,
            ..
        } = ev
        {
            download.total_bytes = *total_bytes;
            download.etag = etag.clone();
            download.last_modified = last_modified.clone();
        }
    }
    assert_eq!(download.etag.as_deref(), Some("\"etag-v1\""));
    assert!(part_path.exists());

    // Server resource changes (new ETag and new content) before resume.
    server.set_route(
        "/changing.bin",
        RouteBehavior::File {
            data: new_payload.clone(),
            etag: Some("\"etag-v2\"".to_string()),
            last_modified: None,
            accept_ranges: true,
            chunk_size: 8192,
            chunk_delay: None,
        },
    );

    let (tx2, mut rx2) = mpsc::channel(64);
    run_download(
        download,
        client,
        RetryPolicy::new(1, 10),
        DownloadControl::new(),
        tx2,
    )
    .await;
    let events2 = collect_events_until_stopped(&mut rx2, Duration::from_secs(5)).await;
    assert!(events2.iter().any(|e| matches!(
        e,
        DownloadEvent::StateChanged {
            state: DownloadState::Completed,
            ..
        }
    )));

    assert!(!part_path.exists());
    let written = tokio::fs::read(&final_path).await.expect("read final file");
    assert_eq!(written, new_payload);
}
