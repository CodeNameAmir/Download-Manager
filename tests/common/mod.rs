#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use cna_dm::domain::{Download, DownloadId, DownloadState};
use cna_dm::engine::downloader::DownloadEvent;

/// Recorded HTTP request metadata captured by [`TestServer`].
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
}

/// Configurable behavior for a route on [`TestServer`].
#[derive(Debug, Clone)]
pub enum RouteBehavior {
    /// Standard payload with optional byte-range support and validators.
    File {
        data: Vec<u8>,
        etag: Option<String>,
        last_modified: Option<String>,
        accept_ranges: bool,
        chunk_size: usize,
        chunk_delay: Option<Duration>,
    },
    /// Standard payload that also advertises a `Content-Disposition` filename.
    FileWithDisposition { data: Vec<u8>, disposition: String },
    /// Streams payload with `Connection: close` and no `Content-Length`.
    UnknownLength {
        data: Vec<u8>,
        chunk_size: usize,
        chunk_delay: Option<Duration>,
    },
    /// Responds with a redirect (e.g., `302 Found`) to `location`.
    Redirect { status: u16, location: String },
    /// Responds with a fixed HTTP status code and empty body.
    Status { code: u16, reason: String },
    /// Returns `failure_code` for the first `remaining_failures` GET requests,
    /// then serves `200 OK` with `data`.
    FailThenSucceed {
        remaining_failures: usize,
        failure_code: u16,
        data: Vec<u8>,
        etag: Option<String>,
    },
    /// For the first `remaining_disconnects` GET requests, sends `200 OK` headers,
    /// writes `disconnect_after_bytes`, flushes, and drops the TCP connection.
    /// Subsequent requests behave like `RouteBehavior::File`.
    DisconnectAfter {
        disconnect_after_bytes: usize,
        remaining_disconnects: usize,
        data: Vec<u8>,
        etag: Option<String>,
        last_modified: Option<String>,
        accept_ranges: bool,
    },
}

struct ServerState {
    routes: HashMap<String, RouteBehavior>,
    requests: HashMap<String, Vec<RecordedRequest>>,
}

/// Local HTTP/1.1 test server backed by `tokio::net::TcpListener`.
pub struct TestServer {
    addr: SocketAddr,
    state: Arc<Mutex<ServerState>>,
    shutdown: CancellationToken,
}

impl TestServer {
    /// Starts a new [`TestServer`] bound to `127.0.0.1:0`.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local test listener");
        let addr = listener.local_addr().expect("listener local_addr");
        let state = Arc::new(Mutex::new(ServerState {
            routes: HashMap::new(),
            requests: HashMap::new(),
        }));
        let shutdown = CancellationToken::new();

        let accept_state = Arc::clone(&state);
        let accept_shutdown = shutdown.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = accept_shutdown.cancelled() => break,
                    res = listener.accept() => {
                        match res {
                            Ok((stream, _)) => {
                                let conn_state = Arc::clone(&accept_state);
                                tokio::spawn(async move {
                                    let _ = handle_connection(stream, conn_state).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });

        Self {
            addr,
            state,
            shutdown,
        }
    }

    /// Registers or replaces the behavior for `path` (e.g., `"/file.bin"`).
    pub fn set_route(&self, path: impl Into<String>, behavior: RouteBehavior) {
        let mut guard = self.state.lock().expect("server state lock");
        guard.routes.insert(path.into(), behavior);
    }

    /// Returns the full `http://127.0.0.1:<port><path>` URL for `path`.
    pub fn url(&self, path: &str) -> String {
        if path.starts_with('/') {
            format!("http://{}{}", self.addr, path)
        } else {
            format!("http://{}/{}", self.addr, path)
        }
    }

    /// Returns all recorded requests for `path`.
    pub fn requests_for(&self, path: &str) -> Vec<RecordedRequest> {
        let guard = self.state.lock().expect("server state lock");
        guard.requests.get(path).cloned().unwrap_or_default()
    }

    /// Returns the total number of requests received for `path`.
    pub fn request_count(&self, path: &str) -> usize {
        self.requests_for(path).len()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    state: Arc<Mutex<ServerState>>,
) -> std::io::Result<()> {
    let raw = read_http_request(&mut stream).await?;
    if raw.is_empty() {
        return Ok(());
    }

    let req = match parse_request(&raw) {
        Some(r) => r,
        None => {
            write_simple_status(&mut stream, 400, "Bad Request").await?;
            return Ok(());
        }
    };

    let behavior = {
        let mut guard = state.lock().expect("server state lock");
        guard
            .requests
            .entry(req.path.clone())
            .or_default()
            .push(req.clone());
        guard.routes.get(&req.path).cloned()
    };

    let Some(behavior) = behavior else {
        write_simple_status(&mut stream, 404, "Not Found").await?;
        return Ok(());
    };

    let is_head = req.method.eq_ignore_ascii_case("HEAD");

    match behavior {
        RouteBehavior::File {
            data,
            etag,
            last_modified,
            accept_ranges,
            chunk_size,
            chunk_delay,
        } => {
            serve_file(
                &mut stream,
                &req,
                is_head,
                &data,
                etag.as_deref(),
                last_modified.as_deref(),
                accept_ranges,
                chunk_size.max(1),
                chunk_delay,
                None,
            )
            .await?;
        }
        RouteBehavior::FileWithDisposition { data, disposition } => {
            serve_file(
                &mut stream,
                &req,
                is_head,
                &data,
                None,
                None,
                true,
                data.len().max(1),
                None,
                Some(&disposition),
            )
            .await?;
        }
        RouteBehavior::UnknownLength {
            data,
            chunk_size,
            chunk_delay,
        } => {
            let headers = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
            stream.write_all(headers.as_bytes()).await?;
            if !is_head {
                write_chunked_body(&mut stream, &data, chunk_size.max(1), chunk_delay).await?;
            }
            stream.flush().await?;
        }
        RouteBehavior::Redirect { status, location } => {
            let reason = status_reason(status);
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).await?;
            stream.flush().await?;
        }
        RouteBehavior::Status { code, reason } => {
            write_simple_status(&mut stream, code, &reason).await?;
        }
        RouteBehavior::FailThenSucceed {
            failure_code,
            data,
            etag,
            ..
        } => {
            let should_fail = if is_head {
                false
            } else {
                let mut guard = state.lock().expect("server state lock");
                if let Some(RouteBehavior::FailThenSucceed {
                    remaining_failures, ..
                }) = guard.routes.get_mut(&req.path)
                {
                    if *remaining_failures > 0 {
                        *remaining_failures -= 1;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };

            if should_fail {
                write_simple_status(&mut stream, failure_code, status_reason(failure_code)).await?;
            } else {
                serve_file(
                    &mut stream,
                    &req,
                    is_head,
                    &data,
                    etag.as_deref(),
                    None,
                    true,
                    data.len().max(1),
                    None,
                    None,
                )
                .await?;
            }
        }
        RouteBehavior::DisconnectAfter {
            disconnect_after_bytes,
            data,
            etag,
            last_modified,
            accept_ranges,
            ..
        } => {
            let should_disconnect = if is_head {
                false
            } else {
                let mut guard = state.lock().expect("server state lock");
                if let Some(RouteBehavior::DisconnectAfter {
                    remaining_disconnects,
                    ..
                }) = guard.routes.get_mut(&req.path)
                {
                    if *remaining_disconnects > 0 {
                        *remaining_disconnects -= 1;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };

            if should_disconnect {
                let total = data.len();
                let mut header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: {}\r\nConnection: close\r\n",
                    if accept_ranges { "bytes" } else { "none" }
                );
                if let Some(etag) = &etag {
                    header.push_str(&format!("ETag: {etag}\r\n"));
                }
                if let Some(lm) = &last_modified {
                    header.push_str(&format!("Last-Modified: {lm}\r\n"));
                }
                header.push_str("\r\n");
                stream.write_all(header.as_bytes()).await?;
                let cutoff = disconnect_after_bytes.min(total);
                stream.write_all(&data[..cutoff]).await?;
                stream.flush().await?;
                // Drop stream immediately to simulate abrupt mid-stream TCP disconnect.
                drop(stream);
            } else {
                serve_file(
                    &mut stream,
                    &req,
                    is_head,
                    &data,
                    etag.as_deref(),
                    last_modified.as_deref(),
                    accept_ranges,
                    data.len().max(1),
                    None,
                    None,
                )
                .await?;
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn serve_file(
    stream: &mut TcpStream,
    req: &RecordedRequest,
    is_head: bool,
    data: &[u8],
    etag: Option<&str>,
    last_modified: Option<&str>,
    accept_ranges: bool,
    chunk_size: usize,
    chunk_delay: Option<Duration>,
    content_disposition: Option<&str>,
) -> std::io::Result<()> {
    let total = data.len();
    let range_header = req.headers.get("range").map(String::as_str);

    let (status_line, body_slice, content_range) = if accept_ranges {
        if let Some(range_val) = range_header {
            match parse_byte_range(range_val, total) {
                Some((start, end)) => {
                    let slice = &data[start..=end];
                    let cr = format!("bytes {start}-{end}/{total}");
                    ("HTTP/1.1 206 Partial Content", slice, Some(cr))
                }
                None => {
                    let resp = format!(
                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    stream.write_all(resp.as_bytes()).await?;
                    stream.flush().await?;
                    return Ok(());
                }
            }
        } else {
            ("HTTP/1.1 200 OK", data, None)
        }
    } else {
        ("HTTP/1.1 200 OK", data, None)
    };

    let mut headers = format!(
        "{status_line}\r\nContent-Length: {}\r\nAccept-Ranges: {}\r\nConnection: close\r\n",
        body_slice.len(),
        if accept_ranges { "bytes" } else { "none" }
    );
    if let Some(cr) = content_range {
        headers.push_str(&format!("Content-Range: {cr}\r\n"));
    }
    if let Some(etag) = etag {
        headers.push_str(&format!("ETag: {etag}\r\n"));
    }
    if let Some(lm) = last_modified {
        headers.push_str(&format!("Last-Modified: {lm}\r\n"));
    }
    if let Some(disposition) = content_disposition {
        headers.push_str(&format!("Content-Disposition: {disposition}\r\n"));
    }
    headers.push_str("\r\n");

    stream.write_all(headers.as_bytes()).await?;
    if !is_head {
        write_chunked_body(stream, body_slice, chunk_size, chunk_delay).await?;
    }
    stream.flush().await?;
    Ok(())
}

async fn write_chunked_body(
    stream: &mut TcpStream,
    data: &[u8],
    chunk_size: usize,
    chunk_delay: Option<Duration>,
) -> std::io::Result<()> {
    for chunk in data.chunks(chunk_size) {
        if stream.write_all(chunk).await.is_err() {
            return Ok(());
        }
        let _ = stream.flush().await;
        if let Some(delay) = chunk_delay {
            tokio::time::sleep(delay).await;
        }
    }
    Ok(())
}

async fn write_simple_status(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
) -> std::io::Result<()> {
    let response =
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 64 * 1024 {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn parse_request(raw: &str) -> Option<RecordedRequest> {
    let mut lines = raw.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let raw_target = parts.next()?;
    let path = raw_target
        .split('?')
        .next()
        .unwrap_or(raw_target)
        .to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    Some(RecordedRequest {
        method,
        path,
        headers,
    })
}

fn parse_byte_range(header: &str, total: usize) -> Option<(usize, usize)> {
    if total == 0 {
        return None;
    }
    let spec = header.strip_prefix("bytes=")?;
    let (start_str, end_str) = spec.split_once('-')?;
    let start: usize = start_str.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_str.is_empty() {
        total - 1
    } else {
        end_str.parse::<usize>().ok()?.min(total - 1)
    };
    if start > end {
        return None;
    }
    Some((start, end))
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        400 => "Bad Request",
        404 => "Not Found",
        416 => "Range Not Satisfiable",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

/// Constructs a test [`Download`] targeting `url` inside `dir`.
pub fn make_download(url: &str, dir: &Path, file_name: &str) -> Download {
    let now = Utc::now();
    Download {
        id: DownloadId::new(),
        url: url::Url::parse(url).expect("valid test URL"),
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

/// Generates deterministic test payload bytes of length `len`.
pub fn sample_bytes(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i.wrapping_mul(31).wrapping_add(17)) & 0xFF) as u8)
        .collect()
}

/// Collects [`DownloadEvent`]s until a terminal/stopped state (`Completed`, `Paused`,
/// `Cancelled`, or `Failed`) is observed or `timeout` elapses.
pub async fn collect_events_until_stopped(
    rx: &mut mpsc::Receiver<DownloadEvent>,
    timeout: Duration,
) -> Vec<DownloadEvent> {
    let mut events = Vec::new();
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            _ = &mut deadline => break,
            maybe_ev = rx.recv() => {
                match maybe_ev {
                    Some(ev) => {
                        let done = matches!(
                            ev,
                            DownloadEvent::StateChanged {
                                state: DownloadState::Completed
                                    | DownloadState::Paused
                                    | DownloadState::Cancelled
                                    | DownloadState::Failed,
                                ..
                            }
                        );
                        events.push(ev);
                        if done {
                            break;
                        }
                    }
                    None => break,
                }
            }
        }
    }

    events
}
