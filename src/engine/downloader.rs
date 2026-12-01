use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::RANGE;
use reqwest::StatusCode;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::domain::{Download, DownloadId, DownloadState, EngineError};
use crate::engine::file_writer::PartFileWriter;
use crate::engine::http_client::{
    metadata_from_headers, parse_content_range_start, probe_remote, RemoteMetadata,
};
use crate::engine::resume::{byte_range_header, evaluate_resume, ResumeDecision};
use crate::engine::retry::{is_retryable, RetryPolicy};
use crate::engine::segmented::{run_segmented_download, SegmentedOutcome, MIN_SEGMENTED_SIZE};
use crate::utils::validation::{
    redact_url_for_logging, redact_url_in_message, resolve_unique_filename, sanitize_filename,
};

/// Configuration for optional multi-connection segmented downloads.
#[derive(Debug, Clone, Copy, Default)]
pub struct MultiConnectionOptions {
    pub enabled: bool,
    pub connections: usize,
}

const PROGRESS_COALESCE_INTERVAL: Duration = Duration::from_millis(150);

/// Events emitted by the download engine to the Application layer over a bounded channel.
#[derive(Debug, Clone)]
pub enum DownloadEvent {
    StateChanged {
        id: DownloadId,
        state: DownloadState,
        error: Option<String>,
    },
    MetadataDiscovered {
        id: DownloadId,
        total_bytes: Option<u64>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
    Progress {
        id: DownloadId,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        speed_bytes_per_sec: f64,
    },
    Completed {
        id: DownloadId,
        total_bytes: u64,
    },
    /// The engine adopted a server-suggested `Content-Disposition` file name.
    FileNameResolved {
        id: DownloadId,
        file_name: String,
    },
}

/// Control handle used by the scheduler to pause or cancel an active download.
#[derive(Debug, Clone)]
pub struct DownloadControl {
    pub cancel_token: CancellationToken,
    pub pause_requested: Arc<AtomicBool>,
}

impl DownloadControl {
    /// Creates a new `DownloadControl` in the active (non-paused, non-cancelled) state.
    pub fn new() -> Self {
        Self {
            cancel_token: CancellationToken::new(),
            pause_requested: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Requests a graceful pause (preserves `.part` file).
    pub fn request_pause(&self) {
        self.pause_requested.store(true, Ordering::SeqCst);
        self.cancel_token.cancel();
    }

    /// Requests cancellation (removes `.part` file).
    pub fn request_cancel(&self) {
        self.pause_requested.store(false, Ordering::SeqCst);
        self.cancel_token.cancel();
    }

    /// Returns `true` if pause was requested.
    pub fn is_paused(&self) -> bool {
        self.pause_requested.load(Ordering::SeqCst)
    }
}

impl Default for DownloadControl {
    fn default() -> Self {
        Self::new()
    }
}

enum AttemptOutcome {
    Completed { total_bytes: u64 },
    Paused,
    Cancelled,
}

/// Executes a single download with resume support, bounded-memory streaming,
/// coalesced progress reporting, and exponential-backoff retries.
pub async fn run_download(
    download: Download,
    client: reqwest::Client,
    retry_policy: RetryPolicy,
    control: DownloadControl,
    event_tx: mpsc::Sender<DownloadEvent>,
) {
    run_download_with_options(
        download,
        client,
        retry_policy,
        MultiConnectionOptions::default(),
        control,
        event_tx,
    )
    .await;
}

/// Executes a single download with optional multi-connection segmented downloading.
pub async fn run_download_with_options(
    mut download: Download,
    client: reqwest::Client,
    retry_policy: RetryPolicy,
    multi: MultiConnectionOptions,
    control: DownloadControl,
    event_tx: mpsc::Sender<DownloadEvent>,
) {
    let id = download.id.clone();
    let safe_url = redact_url_for_logging(&download.url);

    emit_state(&event_tx, &id, DownloadState::Preparing, None).await;

    let mut attempt: u32 = 0;
    loop {
        if control.cancel_token.is_cancelled() {
            handle_stopped(
                &event_tx,
                &id,
                &download.part_file_path(),
                control.is_paused(),
            )
            .await;
            return;
        }

        match execute_attempt(&mut download, &client, multi, &control, &event_tx).await {
            Ok(AttemptOutcome::Completed { total_bytes }) => {
                info!(id = %id, url = %safe_url, total_bytes, "download completed");
                let _ = event_tx
                    .send(DownloadEvent::Completed {
                        id: id.clone(),
                        total_bytes,
                    })
                    .await;
                emit_state(&event_tx, &id, DownloadState::Completed, None).await;
                return;
            }
            Ok(AttemptOutcome::Paused) => {
                debug!(id = %id, url = %safe_url, "download paused");
                emit_state(&event_tx, &id, DownloadState::Paused, None).await;
                return;
            }
            Ok(AttemptOutcome::Cancelled) => {
                debug!(id = %id, url = %safe_url, "download cancelled");
                let _ = tokio::fs::remove_file(download.part_file_path()).await;
                emit_state(&event_tx, &id, DownloadState::Cancelled, None).await;
                return;
            }
            Err(EngineError::Cancelled) => {
                handle_stopped(
                    &event_tx,
                    &id,
                    &download.part_file_path(),
                    control.is_paused(),
                )
                .await;
                return;
            }
            Err(err) => {
                let message = redact_url_in_message(&err.to_string(), &download.url);
                if is_retryable(&err) && attempt < retry_policy.max_retries {
                    let backoff = retry_policy.backoff_duration(attempt);
                    warn!(
                        id = %id,
                        url = %safe_url,
                        attempt = attempt + 1,
                        max_retries = retry_policy.max_retries,
                        backoff_ms = backoff.as_millis() as u64,
                        error = %message,
                        "transient download error; scheduling retry"
                    );
                    emit_state(&event_tx, &id, DownloadState::Retrying, Some(message)).await;

                    tokio::select! {
                        biased;
                        _ = control.cancel_token.cancelled() => {
                            handle_stopped(
                                &event_tx,
                                &id,
                                &download.part_file_path(),
                                control.is_paused(),
                            )
                            .await;
                            return;
                        }
                        _ = tokio::time::sleep(backoff) => {}
                    }
                    attempt += 1;
                } else {
                    warn!(id = %id, url = %safe_url, error = %message, "download failed");
                    emit_state(&event_tx, &id, DownloadState::Failed, Some(message)).await;
                    return;
                }
            }
        }
    }
}

async fn execute_attempt(
    download: &mut Download,
    client: &reqwest::Client,
    multi: MultiConnectionOptions,
    control: &DownloadControl,
    event_tx: &mpsc::Sender<DownloadEvent>,
) -> Result<AttemptOutcome, EngineError> {
    let existing_bytes = existing_part_size(&download.part_file_path()).await;

    if existing_bytes == 0 && multi.enabled && multi.connections > 1 {
        if let Ok(remote) = tokio::select! {
            biased;
            _ = control.cancel_token.cancelled() => return Err(EngineError::Cancelled),
            res = probe_remote(client, &download.url) => res,
        } {
            if remote.accept_ranges {
                if let Some(total_bytes) = remote
                    .content_length
                    .filter(|&len| len >= MIN_SEGMENTED_SIZE)
                {
                    apply_suggested_filename(download, &remote, event_tx).await;
                    update_download_metadata(download, &remote, Some(total_bytes));

                    let _ = event_tx
                        .send(DownloadEvent::MetadataDiscovered {
                            id: download.id.clone(),
                            total_bytes: Some(total_bytes),
                            etag: remote.etag.clone(),
                            last_modified: remote.last_modified.clone(),
                        })
                        .await;

                    match run_segmented_download(
                        download,
                        client,
                        control,
                        event_tx,
                        total_bytes,
                        multi.connections,
                    )
                    .await
                    {
                        Ok(SegmentedOutcome::Completed { total_bytes }) => {
                            return Ok(AttemptOutcome::Completed { total_bytes });
                        }
                        Ok(SegmentedOutcome::Paused) => return Ok(AttemptOutcome::Paused),
                        Ok(SegmentedOutcome::Cancelled) => return Ok(AttemptOutcome::Cancelled),
                        Err(EngineError::RangeNotSupported) => {
                            // Fall back cleanly to single-stream download below.
                        }
                        Err(err) => return Err(err),
                    }
                }
            }
        }
    }

    let resume_offset = if existing_bytes > 0 {
        let remote = tokio::select! {
            biased;
            _ = control.cancel_token.cancelled() => return Err(EngineError::Cancelled),
            res = probe_remote(client, &download.url) => res?,
        };
        // Evaluate against the validators known *before* this probe, then refresh them.
        let decision = match evaluate_resume(
            existing_bytes,
            download.etag.as_deref(),
            download.last_modified.as_deref(),
            download.total_bytes,
            &remote,
        ) {
            ResumeDecision::ResumeFrom(offset) => Some(offset),
            ResumeDecision::RestartFromZero => None,
        };
        update_download_metadata(download, &remote, remote.content_length);
        decision
    } else {
        None
    };

    let mut req = client.get(download.url.clone());
    if let Some(offset) = resume_offset {
        req = req.header(RANGE, byte_range_header(offset, None));
    }

    let mut response = tokio::select! {
        biased;
        _ = control.cancel_token.cancelled() => return Err(EngineError::Cancelled),
        res = req.send() => res?,
    };

    // Handle 416 Range Not Satisfiable by restarting from 0 on a fresh request.
    if resume_offset.is_some() && response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        drop(response);
        response = tokio::select! {
            biased;
            _ = control.cancel_token.cancelled() => return Err(EngineError::Cancelled),
            res = client.get(download.url.clone()).send() => res?,
        };
    }

    let mut response = response.error_for_status()?;
    let mut status = response.status();
    let mut meta: RemoteMetadata = metadata_from_headers(response.headers(), Some(status));

    // A ranged request must be answered with 206 starting exactly at the requested
    // offset. Anything else is unsafe to append, so restart cleanly from zero.
    let mut resume_offset = resume_offset;
    if resume_offset.is_some() {
        if status == StatusCode::PARTIAL_CONTENT {
            let expected = resume_offset.unwrap_or(0);
            if parse_content_range_start(response.headers()) != Some(expected) {
                warn!(
                    id = %download.id,
                    expected,
                    "server returned an unexpected Content-Range; restarting from zero"
                );
                drop(response);
                response = tokio::select! {
                    biased;
                    _ = control.cancel_token.cancelled() => return Err(EngineError::Cancelled),
                    res = client.get(download.url.clone()).send() => res?,
                }
                .error_for_status()?;
                status = response.status();
                meta = metadata_from_headers(response.headers(), Some(status));
                resume_offset = None;
                if status == StatusCode::PARTIAL_CONTENT
                    && parse_content_range_start(response.headers()) != Some(0)
                {
                    return Err(EngineError::InvalidResponse(
                        "server returned a partial response for a full request".to_string(),
                    ));
                }
            }
        } else {
            // 200 OK for a ranged request: the body is the full resource.
            resume_offset = None;
        }
    }

    // A fresh request must never receive a partial body starting past byte 0.
    if resume_offset.is_none()
        && status == StatusCode::PARTIAL_CONTENT
        && parse_content_range_start(response.headers()) != Some(0)
    {
        return Err(EngineError::InvalidResponse(
            "server returned a partial response for a full request".to_string(),
        ));
    }

    // A fresh body may arrive under a server-suggested name. Resuming an existing
    // `.part` must keep its current name so the bytes already on disk stay attached.
    let is_resuming = resume_offset.is_some() && status == StatusCode::PARTIAL_CONTENT;
    if !is_resuming {
        apply_suggested_filename(download, &meta, event_tx).await;
    }

    let (mut writer, total_bytes) = match (resume_offset, status) {
        (Some(offset), StatusCode::PARTIAL_CONTENT) => {
            let writer = PartFileWriter::open_append(download.part_file_path(), offset).await?;
            let total = meta.content_length.or(download.total_bytes);
            (writer, total)
        }
        _ => {
            // Either fresh download or server returned 200 OK instead of 206 Partial Content.
            let writer = PartFileWriter::create_fresh(download.part_file_path()).await?;
            (writer, meta.content_length)
        }
    };
    update_download_metadata(download, &meta, total_bytes);

    let _ = event_tx
        .send(DownloadEvent::MetadataDiscovered {
            id: download.id.clone(),
            total_bytes,
            etag: meta.etag.clone(),
            last_modified: meta.last_modified.clone(),
        })
        .await;

    emit_state(event_tx, &download.id, DownloadState::Downloading, None).await;

    let mut last_emit = Instant::now();
    let mut last_bytes = writer.bytes_written();

    loop {
        tokio::select! {
            biased;
            _ = control.cancel_token.cancelled() => {
                if control.is_paused() {
                    if let Err(err) = writer.flush().await {
                        warn!(id = %download.id, error = %err, "failed to flush .part file on pause");
                    }
                    return Ok(AttemptOutcome::Paused);
                } else {
                    drop(writer);
                    return Ok(AttemptOutcome::Cancelled);
                }
            }
            chunk_res = response.chunk() => {
                match chunk_res? {
                    Some(chunk) => {
                        writer.write_chunk(&chunk).await?;
                        let now = Instant::now();
                        let elapsed = now.duration_since(last_emit);
                        if elapsed >= PROGRESS_COALESCE_INTERVAL {
                            let current = writer.bytes_written();
                            let delta = current.saturating_sub(last_bytes);
                            let speed = delta as f64 / elapsed.as_secs_f64().max(0.001);
                            let _ = event_tx
                                .send(DownloadEvent::Progress {
                                    id: download.id.clone(),
                                    downloaded_bytes: current,
                                    total_bytes,
                                    speed_bytes_per_sec: speed,
                                })
                                .await;
                            last_emit = now;
                            last_bytes = current;
                        }
                    }
                    None => {
                        let final_bytes = writer.bytes_written();
                        let final_path = download.file_path();
                        writer.finalize(&final_path).await?;
                        let _ = event_tx
                            .send(DownloadEvent::Progress {
                                id: download.id.clone(),
                                downloaded_bytes: final_bytes,
                                total_bytes: total_bytes.or(Some(final_bytes)),
                                speed_bytes_per_sec: 0.0,
                            })
                            .await;
                        return Ok(AttemptOutcome::Completed {
                            total_bytes: final_bytes,
                        });
                    }
                }
            }
        }
    }
}

async fn existing_part_size(part_path: &Path) -> u64 {
    match tokio::fs::metadata(part_path).await {
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

/// Adopts a server `Content-Disposition` suggestion when the user did not supply
/// an explicit file name for a fresh (not yet started) download.
async fn apply_suggested_filename(
    download: &mut Download,
    remote: &RemoteMetadata,
    event_tx: &mpsc::Sender<DownloadEvent>,
) {
    if download.file_name_custom {
        return;
    }
    let Some(suggested) = remote.suggested_filename.as_deref() else {
        return;
    };
    let Ok(sanitized) = sanitize_filename(suggested) else {
        return;
    };
    // The URL-derived name already matches the server suggestion; keep the
    // `.part` placeholder the application layer reserved for it.
    if sanitized == download.file_name {
        return;
    }

    // Reserve the new `.part` atomically before releasing the old placeholder so
    // a concurrent download cannot claim the name in between.
    let mut candidate = resolve_unique_filename(&download.destination, &sanitized);
    for _ in 0..100 {
        let part_path = download.destination.join(format!("{candidate}.part"));
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part_path)
            .await
        {
            Ok(_) => {
                let previous_part = download.part_file_path();
                let _ = tokio::fs::remove_file(&previous_part).await;
                download.file_name = candidate.clone();
                let _ = event_tx
                    .send(DownloadEvent::FileNameResolved {
                        id: download.id.clone(),
                        file_name: candidate,
                    })
                    .await;
                return;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = resolve_unique_filename(&download.destination, &sanitized);
            }
            Err(_) => return,
        }
    }
}

/// Keeps the in-flight `Download` copy in sync with the latest remote metadata so
/// validators remain available for retries within the same run.
fn update_download_metadata(
    download: &mut Download,
    remote: &RemoteMetadata,
    total_bytes: Option<u64>,
) {
    if let Some(total) = total_bytes {
        download.total_bytes = Some(total);
    }
    if let Some(etag) = &remote.etag {
        download.etag = Some(etag.clone());
    }
    if let Some(last_modified) = &remote.last_modified {
        download.last_modified = Some(last_modified.clone());
    }
}

async fn handle_stopped(
    event_tx: &mpsc::Sender<DownloadEvent>,
    id: &DownloadId,
    part_path: &Path,
    is_paused: bool,
) {
    if is_paused {
        emit_state(event_tx, id, DownloadState::Paused, None).await;
    } else {
        let _ = tokio::fs::remove_file(part_path).await;
        emit_state(event_tx, id, DownloadState::Cancelled, None).await;
    }
}

async fn emit_state(
    event_tx: &mpsc::Sender<DownloadEvent>,
    id: &DownloadId,
    state: DownloadState,
    error: Option<String>,
) {
    let _ = event_tx
        .send(DownloadEvent::StateChanged {
            id: id.clone(),
            state,
            error,
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::http_client::build_http_client;
    use chrono::Utc;
    use tempfile::tempdir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn make_download(url_str: &str, dir: &Path, file_name: &str) -> Download {
        let now = Utc::now();
        Download {
            id: DownloadId::new(),
            url: url::Url::parse(url_str).unwrap(),
            file_name: file_name.to_string(),
            file_name_custom: false,
            destination: dir.to_path_buf(),
            total_bytes: None,
            downloaded_bytes: 0,
            state: DownloadState::Queued,
            etag: None,
            last_modified: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn download_completes_and_finalizes_file() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let body = b"0123456789abcdef";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"e1\"\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.write_all(body).await;
            }
        });

        let dir = tempdir().unwrap();
        let dl = make_download(&format!("http://{addr}/file.bin"), dir.path(), "file.bin");
        let client = build_http_client(5).unwrap();
        let control = DownloadControl::new();
        let (tx, mut rx) = mpsc::channel(32);

        run_download(dl.clone(), client, RetryPolicy::default(), control, tx).await;

        let mut saw_completed = false;
        while let Some(ev) = rx.recv().await {
            if let DownloadEvent::Completed { total_bytes, .. } = ev {
                assert_eq!(total_bytes, 16);
                saw_completed = true;
            }
        }
        assert!(saw_completed);
        assert_eq!(
            tokio::fs::read(dl.file_path()).await.unwrap(),
            b"0123456789abcdef"
        );
        assert!(!dl.part_file_path().exists());
    }

    #[tokio::test]
    async fn download_resumes_from_existing_part_file() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.starts_with("HEAD ") {
                        let resp = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nAccept-Ranges: bytes\r\nETag: \"v1\"\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else if req.to_ascii_lowercase().contains("range: bytes=4-") {
                        let resp = "HTTP/1.1 206 Partial Content\r\nContent-Length: 6\r\nContent-Range: bytes 4-9/10\r\nETag: \"v1\"\r\n\r\n456789";
                        let _ = socket.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let dir = tempdir().unwrap();
        let mut dl = make_download(&format!("http://{addr}/part.bin"), dir.path(), "part.bin");
        dl.etag = Some("\"v1\"".to_string());
        dl.total_bytes = Some(10);

        tokio::fs::write(dl.part_file_path(), b"0123")
            .await
            .unwrap();

        let client = build_http_client(5).unwrap();
        let control = DownloadControl::new();
        let (tx, mut rx) = mpsc::channel(32);

        run_download(dl.clone(), client, RetryPolicy::default(), control, tx).await;

        let mut completed = false;
        while let Some(ev) = rx.recv().await {
            if let DownloadEvent::Completed { total_bytes, .. } = ev {
                assert_eq!(total_bytes, 10);
                completed = true;
            }
        }
        assert!(completed);
        assert_eq!(
            tokio::fs::read(dl.file_path()).await.unwrap(),
            b"0123456789"
        );
    }

    #[tokio::test]
    async fn download_pause_preserves_part_and_cancel_removes_part() {
        let dir = tempdir().unwrap();
        let dl = make_download("http://127.0.0.1:9/ignored", dir.path(), "x.bin");
        tokio::fs::write(dl.part_file_path(), b"partial")
            .await
            .unwrap();

        // Test pause when already signalled before start
        let client = build_http_client(5).unwrap();
        let control_pause = DownloadControl::new();
        control_pause.request_pause();
        let (tx, mut rx) = mpsc::channel(16);
        run_download(
            dl.clone(),
            client.clone(),
            RetryPolicy::default(),
            control_pause,
            tx,
        )
        .await;

        let mut states = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let DownloadEvent::StateChanged { state, .. } = ev {
                states.push(state);
            }
        }
        assert_eq!(states.last(), Some(&DownloadState::Paused));
        assert!(dl.part_file_path().exists());

        // Test cancel removes .part file
        let control_cancel = DownloadControl::new();
        control_cancel.request_cancel();
        let (tx2, mut rx2) = mpsc::channel(16);
        run_download(
            dl.clone(),
            client,
            RetryPolicy::default(),
            control_cancel,
            tx2,
        )
        .await;

        let mut states2 = Vec::new();
        while let Some(ev) = rx2.recv().await {
            if let DownloadEvent::StateChanged { state, .. } = ev {
                states2.push(state);
            }
        }
        assert_eq!(states2.last(), Some(&DownloadState::Cancelled));
        assert!(!dl.part_file_path().exists());
    }
}
