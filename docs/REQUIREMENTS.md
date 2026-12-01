# CNA-DM — Software Requirements Specification

This document defines the functional and non-functional requirements for **CNA-DM** (CNA Download Manager), aligned with [ARCHITECTURE.md](ARCHITECTURE.md).

---

## 1. Functional Requirements

### 1.1 Download Management
- **FR-01 (HTTP/HTTPS Downloads):** The application shall support downloading files over HTTP and HTTPS, including following HTTP redirects safely.
- **FR-02 (Streaming I/O):** The download engine shall stream network response chunks directly to disk without buffering entire files in memory.
- **FR-03 (Metadata Detection):** The engine shall inspect `Content-Length`, `ETag`, `Last-Modified`, `Accept-Ranges`, and `Content-Disposition` headers when available, and gracefully handle unknown content lengths.
- **FR-04 (State Lifecycle):** Every download shall follow an explicit, validated state machine (`Queued`, `Preparing`, `Downloading`, `Pausing`, `Paused`, `Retrying`, `Completed`, `Failed`, `Cancelled`). Completed downloads shall not transition back to `Downloading`.
- **FR-05 (Pause & Resume):** Users shall be able to pause active downloads and resume paused downloads. Resumption shall use HTTP `Range` requests only after verifying resource compatibility (`ETag`, `Last-Modified`, `Content-Length`, `Accept-Ranges`); if incompatible or unsupported, the engine shall safely restart from byte 0.
- **FR-06 (Cancellation):** Users shall be able to cancel queued, active, or paused downloads cleanly, releasing network and file handles.
- **FR-07 (Retry Policy):** Transient network or server failures shall trigger configurable retry policies with backoff before transitioning to `Failed`.
- **FR-08 (Queue & Concurrency):** The application shall maintain a download queue and enforce a configurable maximum number of concurrent active downloads.

### 1.2 Persistence & Recovery
- **FR-09 (Metadata Storage):** Download metadata, states, queue order, destination paths, and resume validators (`etag`, `last_modified`) shall be persisted in SQLite. File contents shall never be stored in SQLite.
- **FR-10 (Versioned Migrations):** Database schema updates shall use versioned migrations.
- **FR-11 (Crash Recovery):** On startup after an unexpected exit, previously active or preparing downloads shall recover safely into a resumable or paused/queued state without data corruption.

### 1.3 User Interface
- **FR-12 (Main Navigation):** The UI shall provide navigation for Dashboard, Downloads, Queue, Completed, Failed, and Settings.
- **FR-13 (Dashboard Summary):** The Dashboard shall display active downloads, aggregate download speed, completed count, queue status, and recent activity.
- **FR-14 (Download Item Controls):** Each download item shall display file name, source hostname, file size, progress, current speed, estimated remaining time (ETA), current state, and context-appropriate actions (Pause/Resume, Cancel, Open File / Open Folder when completed).
- **FR-15 (Native Dialogs & OS Integration):** Users shall be able to select destination folders via native OS file dialogs and open completed files or destination folders using OS integration.

### 1.4 Non-Goals (v0.1.0)
- Browser extensions, website video extraction, BitTorrent, cloud sync, automatic software installation, DRM-protected content, and elevated background services are explicitly out of scope for the initial release.

---

## 2. Non-Functional Requirements

### 2.1 Architecture & Maintainability
- **NFR-01 (5-Layer Separation):** Presentation (`ui/`), Application, Download Engine, Persistence, and Platform Integration layers shall remain strictly decoupled.
- **NFR-02 (Slint Independence):** The Download Engine and Persistence layers shall have zero dependency on Slint.
- **NFR-03 (Error Safety):** Production Rust code shall propagate errors via `Result` and `thiserror`/`anyhow` and must not use `.unwrap()`.

### 2.2 Performance & Resource Efficiency
- **NFR-04 (Low Footprint):** Memory usage shall remain low and bounded regardless of downloaded file size (see [PERFORMANCE.md](PERFORMANCE.md)).
- **NFR-05 (UI Responsiveness):** Progress updates shall be coalesced at a bounded interval so the UI thread is never flooded by per-chunk network events or blocked by database/disk I/O.
- **NFR-06 (Bounded Concurrency):** Channels and background tasks shall be bounded to prevent unbounded memory growth.

### 2.3 Cross-Platform Compatibility
- **NFR-07 (Target Platforms):** The application shall build, pass tests, and run on **Windows 10/11** and **Linux** desktop environments.
- **NFR-08 (Platform Paths):** XDG directories on Linux and standard AppData directories on Windows shall be used; platform-specific paths shall never be hardcoded.

### 2.4 Security
- **NFR-09 (URL & Path Safety):** All URLs shall be validated before download; suggested filenames shall be sanitized; path traversal (`..`, absolute/rooted escapes) shall be rejected.
- **NFR-10 (TLS Security):** TLS certificate verification (`rustls-tls`) shall remain enabled by default.
- **NFR-11 (Safe File Opening):** Downloaded files shall never be executed automatically or via shell interpolation; users shall be warned before opening executable files.
- **NFR-12 (Log Hygiene):** Sensitive URLs, query tokens, and credentials shall not be exposed in logs or plaintext storage.
