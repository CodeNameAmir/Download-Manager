# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-11-30

### Added
- **5-Layer Architecture:** Established separation across Presentation (Slint), Application, Download Engine, Persistence (SQLite), and Platform Integration layers.
- **Core Download Engine:**
  - Streaming HTTP/HTTPS downloads with `reqwest` (`rustls-tls`) and `tokio`.
  - Redirect handling, `Content-Length` detection, and streaming file writes.
  - Pause, resume, and cancellation support using HTTP `Range` requests with `ETag`, `Last-Modified`, `Content-Length`, and `Accept-Ranges` validation.
  - Configurable concurrency limits, connection timeouts, and retry policies.
  - Optional multi-connection segmented downloads over HTTP `Range` for large, range-capable resources.
  - `Content-Disposition` filename detection for automatic download naming.
- **Domain Model:** Typed `Download`, `DownloadId`, and `DownloadState` enum with explicit, validated state transitions (`Queued`, `Preparing`, `Downloading`, `Pausing`, `Paused`, `Retrying`, `Completed`, `Failed`, `Cancelled`).
- **Persistence:** SQLite metadata storage via `rusqlite` with versioned schema migrations (v1 base table, v2 `file_name_custom`) and crash recovery, including re-enqueuing downloads that were queued at shutdown.
- **Modern Dark UI:** Slint desktop interface with Dashboard, Downloads, Queue, Completed, Failed, and Settings views, plus coalesced progress updates.
- **Platform Integration:** Cross-platform support for Linux (XDG directories) and Windows 10/11 (AppData), native file dialogs (`rfd`), and file/folder opening.
- **CI/CD & Documentation:** GitHub Actions CI (`ubuntu-latest` and `windows-latest`), release workflow, architecture/requirements/UI/performance documentation, and MIT license.
