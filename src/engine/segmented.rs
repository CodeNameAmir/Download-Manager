use std::io::SeekFrom;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::RANGE;
use reqwest::StatusCode;
use tokio::fs::OpenOptions;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::domain::{Download, DownloadState, EngineError};
use crate::engine::downloader::{DownloadControl, DownloadEvent};
use crate::engine::http_client::parse_content_range_start;
use crate::engine::resume::byte_range_header;

/// Minimum file size (1 MiB) before multi-connection segmented downloading is used.
pub const MIN_SEGMENTED_SIZE: u64 = 1_048_576;
const PROGRESS_COALESCE_INTERVAL: Duration = Duration::from_millis(150);

/// A contiguous inclusive byte range `[start, end_inclusive]` for a single segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteSegment {
    pub index: usize,
    pub start: u64,
    pub end_inclusive: u64,
}

impl ByteSegment {
    /// Returns the number of bytes covered by this segment.
    pub fn len(&self) -> u64 {
        self.end_inclusive - self.start + 1
    }

    /// Returns `true` if the segment covers zero bytes (never true for valid inclusive ranges).
    pub fn is_empty(&self) -> bool {
        self.end_inclusive < self.start
    }
}

/// Splits `total_bytes` into up to `connections` non-overlapping contiguous byte segments.
pub fn compute_segments(total_bytes: u64, connections: usize) -> Vec<ByteSegment> {
    if total_bytes == 0 {
        return Vec::new();
    }
    let count = (connections.clamp(1, 16) as u64).min(total_bytes);
    let base_size = total_bytes / count;
    let remainder = total_bytes % count;

    let mut segments = Vec::with_capacity(count as usize);
    let mut offset = 0u64;
    for idx in 0..count {
        let extra = u64::from(idx < remainder);
        let seg_len = base_size + extra;
        let end_inclusive = offset + seg_len - 1;
        segments.push(ByteSegment {
            index: idx as usize,
            start: offset,
            end_inclusive,
        });
        offset = end_inclusive + 1;
    }
    segments
}

/// Outcome of a segmented multi-connection download attempt.
pub enum SegmentedOutcome {
    Completed { total_bytes: u64 },
    Paused,
    Cancelled,
}

/// Executes a fresh multi-connection segmented download for a server that supports byte ranges
/// and reported a known `total_bytes`.
pub async fn run_segmented_download(
    download: &Download,
    client: &reqwest::Client,
    control: &DownloadControl,
    event_tx: &mpsc::Sender<DownloadEvent>,
    total_bytes: u64,
    connections: usize,
) -> Result<SegmentedOutcome, EngineError> {
    let part_path = download.part_file_path();
    let final_path = download.file_path();
    let segments = compute_segments(total_bytes, connections);
    if segments.len() <= 1 {
        return Err(EngineError::RangeNotSupported);
    }

    if let Some(parent) = part_path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }

    // Pre-allocate `.part` file to exact total size.
    {
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&part_path)
            .await?;
        file.set_len(total_bytes).await?;
        file.sync_all().await?;
    }

    let _ = event_tx
        .send(DownloadEvent::StateChanged {
            id: download.id.clone(),
            state: DownloadState::Downloading,
            error: None,
        })
        .await;

    let downloaded_counter = Arc::new(AtomicU64::new(0));
    let mut join_set: JoinSet<Result<(), EngineError>> = JoinSet::new();

    for seg in segments {
        let seg_client = client.clone();
        let seg_url = download.url.clone();
        let seg_part_path = part_path.to_path_buf();
        let seg_control = control.clone();
        let seg_counter = Arc::clone(&downloaded_counter);

        join_set.spawn(async move {
            download_segment(
                seg,
                seg_client,
                seg_url,
                seg_part_path,
                seg_control,
                seg_counter,
            )
            .await
        });
    }

    let start_time = Instant::now();
    let mut progress_ticker = tokio::time::interval(PROGRESS_COALESCE_INTERVAL);
    progress_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            biased;
            _ = control.cancel_token.cancelled() => {
                join_set.abort_all();
                while join_set.join_next().await.is_some() {}
                return Ok(if control.is_paused() {
                    SegmentedOutcome::Paused
                } else {
                    SegmentedOutcome::Cancelled
                });
            }
            _ = progress_ticker.tick() => {
                let bytes = downloaded_counter.load(Ordering::Relaxed);
                let elapsed = start_time.elapsed().as_secs_f64();
                let speed = if elapsed > 0.0 { bytes as f64 / elapsed } else { 0.0 };
                let _ = event_tx.try_send(DownloadEvent::Progress {
                    id: download.id.clone(),
                    downloaded_bytes: bytes,
                    total_bytes: Some(total_bytes),
                    speed_bytes_per_sec: speed,
                });
            }
            res = join_set.join_next() => {
                match res {
                    Some(Ok(Ok(()))) => {
                        // Segment finished; continue waiting for remaining segments.
                    }
                    Some(Ok(Err(err))) => {
                        join_set.abort_all();
                        while join_set.join_next().await.is_some() {}
                        return Err(err);
                    }
                    Some(Err(join_err)) => {
                        join_set.abort_all();
                        while join_set.join_next().await.is_some() {}
                        return Err(EngineError::InvalidResponse(format!(
                            "segment task failed: {join_err}"
                        )));
                    }
                    None => {
                        // All segments completed successfully.
                        break;
                    }
                }
            }
        }
    }

    let final_bytes = downloaded_counter.load(Ordering::Relaxed);
    let _ = event_tx
        .send(DownloadEvent::Progress {
            id: download.id.clone(),
            downloaded_bytes: final_bytes,
            total_bytes: Some(total_bytes),
            speed_bytes_per_sec: 0.0,
        })
        .await;

    if let Some(parent) = final_path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }
    tokio::fs::rename(&part_path, &final_path).await?;

    Ok(SegmentedOutcome::Completed { total_bytes })
}

async fn download_segment(
    seg: ByteSegment,
    client: reqwest::Client,
    url: url::Url,
    part_path: std::path::PathBuf,
    control: DownloadControl,
    counter: Arc<AtomicU64>,
) -> Result<(), EngineError> {
    let range_val = byte_range_header(seg.start, Some(seg.end_inclusive));
    let response = tokio::select! {
        biased;
        _ = control.cancel_token.cancelled() => return Err(EngineError::Cancelled),
        res = client.get(url).header(RANGE, range_val).send() => res?,
    };

    let mut response = response.error_for_status()?;
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(EngineError::RangeNotSupported);
    }
    if parse_content_range_start(response.headers()) != Some(seg.start) {
        return Err(EngineError::RangeNotSupported);
    }

    let mut file = OpenOptions::new()
        .write(true)
        .truncate(false)
        .open(&part_path)
        .await?;
    file.seek(SeekFrom::Start(seg.start)).await?;

    let expected_len = seg.len();
    let mut written: u64 = 0;

    loop {
        let chunk_res = tokio::select! {
            biased;
            _ = control.cancel_token.cancelled() => return Err(EngineError::Cancelled),
            res = response.chunk() => res,
        };

        match chunk_res? {
            Some(chunk) => {
                let remaining = expected_len.saturating_sub(written) as usize;
                let slice = if chunk.len() > remaining {
                    &chunk[..remaining]
                } else {
                    &chunk[..]
                };
                if !slice.is_empty() {
                    file.write_all(slice).await?;
                    written += slice.len() as u64;
                    counter.fetch_add(slice.len() as u64, Ordering::Relaxed);
                }
                if written >= expected_len {
                    break;
                }
            }
            None => break,
        }
    }

    if written < expected_len {
        return Err(EngineError::InvalidResponse(format!(
            "segment {} ended early: expected {expected_len} bytes, got {written}",
            seg.index
        )));
    }

    file.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_segments_divides_evenly_and_with_remainder() {
        let segs = compute_segments(10, 4);
        assert_eq!(segs.len(), 4);
        assert_eq!(segs[0].start, 0);
        assert_eq!(segs[0].end_inclusive, 2); // len 3
        assert_eq!(segs[1].start, 3);
        assert_eq!(segs[1].end_inclusive, 5); // len 3
        assert_eq!(segs[2].start, 6);
        assert_eq!(segs[2].end_inclusive, 7); // len 2
        assert_eq!(segs[3].start, 8);
        assert_eq!(segs[3].end_inclusive, 9); // len 2

        let total: u64 = segs.iter().map(ByteSegment::len).sum();
        assert_eq!(total, 10);
    }

    #[test]
    fn compute_segments_handles_small_or_zero_sizes() {
        assert!(compute_segments(0, 4).is_empty());

        let segs = compute_segments(2, 8);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].len(), 1);
        assert_eq!(segs[1].len(), 1);
    }
}
