# CNA-DM — Project Roadmap

CNA-DM follows a phased, benchmark-driven roadmap prioritizing correctness, reliability, and resource efficiency before expanding feature scope.

---

## Phase 1: v0.1.0 — Core Foundation

**Goal:** Deliver a reliable, single-stream, cross-platform download manager with persistent state and a Modern Dark Slint UI.

- **Domain & State Machine:**
  - `Download`, `DownloadId`, and `DownloadState` with validated transitions.
  - Typed error hierarchy (`thiserror`).
- **Single-Stream Download Engine:**
  - Async HTTP/HTTPS streaming (`reqwest` + `tokio`) with redirect handling.
  - Streaming disk writes via `tokio::fs`.
  - Pause, resume, and cancellation with HTTP `Range` validation (`ETag`, `Last-Modified`, `Content-Length`, `Accept-Ranges`).
  - Configurable concurrency scheduler, timeouts, and retry backoff.
- **Persistence:**
  - SQLite metadata store (`rusqlite`) with versioned migrations and crash recovery.
- **Presentation & Platform:**
  - Slint Modern Dark UI (Dashboard, Downloads, Queue, Completed, Failed, Settings).
  - Coalesced progress updates over bounded channels.
  - Native file dialogs (`rfd`), XDG/AppData directories (`directories`), and file/folder open integration.
- **Quality & CI:**
  - Unit and local-server integration tests.
  - GitHub Actions CI for Linux (`ubuntu-latest`) and Windows (`windows-latest`).

---

## Phase 2: v0.2.0 — Multi-Connection & Polish

**Goal:** Improve throughput on high-latency links and refine daily usability without sacrificing memory or stability.

- **Optional Multi-Connection Downloads:**
  - Segmented `Range` downloading enabled strictly when `Accept-Ranges: bytes`, known `Content-Length`, and consistent validator headers are present.
  - Safe segment boundary tracking and persistent segment state in SQLite.
  - Configurable max connections per download.
- **Queue & Scheduling Enhancements:**
  - Per-download and global bandwidth throttling (token bucket).
  - Queue reordering (move up/down, prioritize).
  - Automatic filename collision resolution (`file (1).ext`).
- **UI/UX Polish:**
  - Drag-and-drop URL input and clipboard URL detection (opt-in).
  - Executable file open warning dialog.
  - Detailed download inspector drawer (headers, checksums, retry log).
  - Keyboard shortcuts and accessibility refinements.

---

## Phase 3: v0.3.0 — Packaging & Benchmarks

**Goal:** Streamline distribution for end users and establish automated performance regression tracking.

- **Distribution & Packaging:**
  - Linux AppImage (and/or `.deb` / Flatpak manifest) release artifacts.
  - Windows portable `.zip` and MSI/NSIS installer.
  - Automated release artifact generation and checksums in `.github/workflows/release.yml`.
- **Benchmarks & Optimization:**
  - Reproducible Criterion/custom benchmark suite for throughput, memory footprint, startup time, and UI frame pacing.
  - Binary size auditing (`cargo-bloat`) and profile-guided optimization evaluation.
  - Published benchmark results in `docs/PERFORMANCE.md`.
- **Integrity & Verification:**
  - Optional SHA-256 / SHA-512 checksum verification on completed downloads.
