use std::time::Duration;

use reqwest::header::{
    HeaderMap, ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, ETAG,
    LAST_MODIFIED, RANGE,
};
use reqwest::StatusCode;
use tracing::{debug, warn};

use crate::domain::EngineError;
use crate::utils::validation::{redact_url_for_logging, sanitize_filename};

const USER_AGENT: &str = "CNA-DM/0.1";
const MAX_REDIRECTS: usize = 10;

/// Metadata discovered from a remote HTTP resource.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteMetadata {
    pub content_length: Option<u64>,
    pub accept_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub suggested_filename: Option<String>,
}

/// Builds a configured `reqwest::Client` with TLS verification enabled,
/// a connect timeout, the `CNA-DM/0.1` User-Agent, and a safe redirect policy.
pub fn build_http_client(timeout_secs: u64) -> Result<reqwest::Client, EngineError> {
    let connect_timeout = timeout_secs.max(1);
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(connect_timeout))
        // A stalled transfer must not hang forever; the read timeout bounds each
        // individual read without limiting the total duration of large downloads.
        .read_timeout(Duration::from_secs(connect_timeout.max(30)))
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS))
        .build()?;
    Ok(client)
}

/// Probes a remote URL using `HEAD` (falling back to a `Range: bytes=0-0` `GET`
/// if `HEAD` returns `405 Method Not Allowed` or `501 Not Implemented`).
pub async fn probe_remote(
    client: &reqwest::Client,
    url: &url::Url,
) -> Result<RemoteMetadata, EngineError> {
    let safe_url = redact_url_for_logging(url);
    debug!(url = %safe_url, "probing remote metadata via HEAD");

    let head_resp = client.head(url.clone()).send().await?;
    let status = head_resp.status();

    if status == StatusCode::METHOD_NOT_ALLOWED || status == StatusCode::NOT_IMPLEMENTED {
        debug!(
            url = %safe_url,
            status = status.as_u16(),
            "HEAD not supported; falling back to ranged GET"
        );
        return probe_via_ranged_get(client, url).await;
    }

    let head_resp = head_resp.error_for_status()?;
    Ok(metadata_from_headers(head_resp.headers(), None))
}

async fn probe_via_ranged_get(
    client: &reqwest::Client,
    url: &url::Url,
) -> Result<RemoteMetadata, EngineError> {
    let resp = client
        .get(url.clone())
        .header(RANGE, "bytes=0-0")
        .send()
        .await?
        .error_for_status()?;

    let status = resp.status();
    let headers = resp.headers().clone();
    // Drop response immediately without downloading body.
    drop(resp);

    let mut meta = metadata_from_headers(&headers, Some(status));
    if status == StatusCode::PARTIAL_CONTENT {
        meta.accept_ranges = true;
    }
    Ok(meta)
}

/// Extracts `RemoteMetadata` from HTTP response headers.
pub(crate) fn metadata_from_headers(
    headers: &HeaderMap,
    status: Option<StatusCode>,
) -> RemoteMetadata {
    let content_length = if status == Some(StatusCode::PARTIAL_CONTENT) {
        parse_content_range_total(headers).or_else(|| parse_content_length(headers))
    } else {
        parse_content_length(headers)
    };

    let accept_ranges = headers
        .get(ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("bytes"))
        });

    let etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let last_modified = headers
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let suggested_filename = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_disposition_filename)
        .and_then(|raw| match sanitize_filename(&raw) {
            Ok(safe) => Some(safe),
            Err(err) => {
                warn!(error = %err, "ignoring unsafe Content-Disposition filename");
                None
            }
        });

    RemoteMetadata {
        content_length,
        accept_ranges,
        etag,
        last_modified,
        suggested_filename,
    }
}

fn parse_content_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn parse_content_range_total(headers: &HeaderMap) -> Option<u64> {
    let raw = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    let (_, total_part) = raw.rsplit_once('/')?;
    let trimmed = total_part.trim();
    if trimmed == "*" {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

/// Parses the first byte position from a `Content-Range` header
/// (e.g. `bytes 200-1023/2048` yields `Some(200)`).
pub(crate) fn parse_content_range_start(headers: &HeaderMap) -> Option<u64> {
    let raw = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    let mut parts = raw.split_whitespace();
    let unit = parts.next()?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let range = parts.next()?;
    let (start, _) = range.split_once('-')?;
    start.trim().parse::<u64>().ok()
}

/// Parses a filename from a `Content-Disposition` header value.
/// Supports `filename*=UTF-8''...` (RFC 5987) and `filename="..."` / `filename=...`.
pub(crate) fn parse_content_disposition_filename(header: &str) -> Option<String> {
    let mut fallback: Option<String> = None;

    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = strip_ascii_prefix(trimmed, "filename*=") {
            if let Some(decoded) = parse_rfc5987_value(rest) {
                return Some(decoded);
            }
        } else if let Some(rest) = strip_ascii_prefix(trimmed, "filename=") {
            let unquoted = rest.trim().trim_matches('"').trim();
            if !unquoted.is_empty() {
                fallback = Some(unquoted.to_string());
            }
        }
    }

    fallback
}

fn strip_ascii_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn parse_rfc5987_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    // Format: charset'language'value (e.g. UTF-8''my%20file.zip)
    let mut parts = trimmed.splitn(3, '\'');
    let _charset = parts.next()?;
    let _lang = parts.next()?;
    let encoded = parts.next()?;
    let decoded = percent_decode(encoded);
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn build_client_succeeds() {
        let client = build_http_client(15);
        assert!(client.is_ok());
    }

    #[test]
    fn parse_content_disposition_variants() {
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=\"report.pdf\""),
            Some("report.pdf".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=archive.tar.gz"),
            Some("archive.tar.gz".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename(
                "attachment; filename=\"fallback.txt\"; filename*=UTF-8''my%20file.txt"
            ),
            Some("my file.txt".to_string())
        );
        assert_eq!(parse_content_disposition_filename("inline"), None);
    }

    #[test]
    fn metadata_from_headers_extracts_all_fields() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_LENGTH, "1048576".parse().unwrap());
        headers.insert(ACCEPT_RANGES, "bytes".parse().unwrap());
        headers.insert(ETAG, "\"abc123\"".parse().unwrap());
        headers.insert(
            LAST_MODIFIED,
            "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap(),
        );
        headers.insert(
            CONTENT_DISPOSITION,
            "attachment; filename=\"ubuntu.iso\"".parse().unwrap(),
        );

        let meta = metadata_from_headers(&headers, Some(StatusCode::OK));
        assert_eq!(meta.content_length, Some(1_048_576));
        assert!(meta.accept_ranges);
        assert_eq!(meta.etag.as_deref(), Some("\"abc123\""));
        assert_eq!(
            meta.last_modified.as_deref(),
            Some("Wed, 21 Oct 2015 07:28:00 GMT")
        );
        assert_eq!(meta.suggested_filename.as_deref(), Some("ubuntu.iso"));
    }

    #[test]
    fn metadata_parses_content_range_on_206() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_LENGTH, "1".parse().unwrap());
        headers.insert(CONTENT_RANGE, "bytes 0-0/4096".parse().unwrap());

        let meta = metadata_from_headers(&headers, Some(StatusCode::PARTIAL_CONTENT));
        assert_eq!(meta.content_length, Some(4096));
    }

    #[test]
    fn parse_content_range_start_extracts_first_byte() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_RANGE, "bytes 200-1023/2048".parse().unwrap());
        assert_eq!(parse_content_range_start(&headers), Some(200));

        headers.insert(CONTENT_RANGE, "BYTES 0-0/*".parse().unwrap());
        assert_eq!(parse_content_range_start(&headers), Some(0));

        headers.insert(CONTENT_RANGE, "items 0-10/20".parse().unwrap());
        assert_eq!(parse_content_range_start(&headers), None);

        headers.remove(CONTENT_RANGE);
        assert_eq!(parse_content_range_start(&headers), None);
    }

    #[tokio::test]
    async fn probe_remote_head_and_405_fallback() {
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
                    if req.starts_with("HEAD /head-ok") {
                        let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2048\r\nAccept-Ranges: bytes\r\nETag: \"v1\"\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else if req.starts_with("HEAD /no-head") {
                        let resp = "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else if req.starts_with("GET /no-head") {
                        let resp = "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 0-0/8192\r\nETag: \"v2\"\r\n\r\nA";
                        let _ = socket.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let client = build_http_client(5).unwrap();

        let url1 = url::Url::parse(&format!("http://{addr}/head-ok")).unwrap();
        let meta1 = probe_remote(&client, &url1).await.unwrap();
        assert_eq!(meta1.content_length, Some(2048));
        assert!(meta1.accept_ranges);
        assert_eq!(meta1.etag.as_deref(), Some("\"v1\""));

        let url2 = url::Url::parse(&format!("http://{addr}/no-head")).unwrap();
        let meta2 = probe_remote(&client, &url2).await.unwrap();
        assert_eq!(meta2.content_length, Some(8192));
        assert!(meta2.accept_ranges);
        assert_eq!(meta2.etag.as_deref(), Some("\"v2\""));
    }
}
