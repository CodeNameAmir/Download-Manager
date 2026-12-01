//! Layer 3: HTTP/HTTPS Download Engine.
//!
//! This module is completely independent of Slint and UI types. It handles
//! HTTP probing, streaming downloads, byte-range resume evaluation, retry
//! policies, `.part` file writing, and concurrency scheduling.

pub mod downloader;
pub mod file_writer;
pub mod http_client;
pub mod resume;
pub mod retry;
pub mod scheduler;
pub mod segmented;

pub use downloader::{
    run_download, run_download_with_options, DownloadControl, DownloadEvent, MultiConnectionOptions,
};
pub use file_writer::PartFileWriter;
pub use http_client::{build_http_client, probe_remote, RemoteMetadata};
pub use resume::{byte_range_header, evaluate_resume, ResumeDecision};
pub use retry::{is_retryable, RetryPolicy};
pub use scheduler::DownloadScheduler;
pub use segmented::{compute_segments, run_segmented_download, ByteSegment, MIN_SEGMENTED_SIZE};
