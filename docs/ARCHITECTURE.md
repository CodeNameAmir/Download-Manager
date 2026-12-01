# CNA-DM — Software Architecture Document

**Project:** CNA Download Manager  
**Short Name:** CNA-DM  
**Repository:** `cna-dm`  
**Language:** Rust  
**GUI Framework:** Slint  
**Platforms:** Windows 10/11 and Linux  
**License:** MIT  
**UI Theme:** Modern Dark  
**Optimization Goal:** Aggressive, benchmark-driven optimization  
**Status:** Initial Architecture

---

## 1. Project Vision

CNA-DM is a lightweight, native, cross-platform download manager built with Rust and Slint.

The application aims to provide a professional download management experience while maintaining low memory usage, fast startup time, efficient network operations, and a small application footprint.

The application must support Windows and Linux from the beginning.

### Primary Goals

- Lightweight native desktop application.
- Reliable HTTP and HTTPS downloads.
- Pause, resume, and recovery of interrupted downloads.
- Concurrent download management.
- Optional multi-connection downloading.
- Persistent download history and queue.
- Modern Dark UI.
- Cross-platform architecture.
- Open-source development and professional documentation.

### Non-Goals for the Initial Release

- Browser extensions.
- Video extraction from websites.
- Torrent support.
- Cloud synchronization.
- Automatic software installation.
- Downloading DRM-protected content.
- Background services requiring elevated privileges.

These features may be considered after the core application is stable.

---

## 2. Technology Stack

| Component | Technology |
|---|---|
| Programming Language | Rust |
| GUI Framework | Slint |
| Async Runtime | Tokio |
| HTTP Client | Reqwest |
| Database | SQLite |
| Database Access | rusqlite |
| Serialization | Serde |
| Error Handling | thiserror |
| Application Errors | anyhow |
| Logging | tracing |
| Logging Subscriber | tracing-subscriber |
| URL Handling | url |
| File Dialogs | rfd |
| Testing | Cargo Test |
| CI | GitHub Actions |

Dependency selection must be reviewed before implementation.

Prefer mature, actively maintained dependencies with minimal transitive dependency overhead.

Avoid introducing a dependency when a small, maintainable implementation using the standard library is sufficient.

---

## 3. High-Level Architecture

The application consists of five logical layers.

### Layer 1: Presentation

Responsibilities:

- Render the user interface.
- Display download progress.
- Display download speed.
- Display estimated remaining time.
- Handle user interactions.
- Display errors and notifications.

Technology:

- Slint UI.
- Slint components.
- Slint models.

The UI must not directly perform HTTP requests, file operations, or database queries.

### Layer 2: Application Layer

Responsibilities:

- Coordinate download operations.
- Manage application state.
- Handle commands from the UI.
- Coordinate queue scheduling.
- Coordinate download recovery.
- Manage application lifecycle.

This layer acts as the interface between the GUI and the download engine.

### Layer 3: Download Engine

Responsibilities:

- HTTP and HTTPS requests.
- Download streaming.
- File writing.
- Pause and resume.
- Retry policies.
- Range requests.
- Concurrent downloads.
- Integrity verification.
- Error handling.

This layer must be independent of Slint.

### Layer 4: Persistence

Responsibilities:

- Store download metadata.
- Store download states.
- Store queue information.
- Store destination paths.
- Recover interrupted downloads.
- Maintain download history.

SQLite is the initial persistence solution.

### Layer 5: Platform Integration

Responsibilities:

- File dialogs.
- Opening downloaded files.
- Opening destination folders.
- Platform-specific application packaging.
- Windows and Linux integration.

Platform-specific behavior must be isolated behind interfaces where practical.

---

## 4. Proposed Project Structure

```text
cna-dm/
├── AGENTS.md
├── Cargo.toml
├── Cargo.lock
├── README.md
├── LICENSE
├── CONTRIBUTING.md
├── CHANGELOG.md
├── docs/
│   ├── REQUIREMENTS.md
│   ├── ARCHITECTURE.md
│   ├── ROADMAP.md
│   ├── UI_GUIDELINES.md
│   └── PERFORMANCE.md
├── ui/
│   ├── app.slint
│   ├── components/
│   │   ├── sidebar.slint
│   │   ├── download_item.slint
│   │   ├── progress_bar.slint
│   │   └── status_badge.slint
│   └── pages/
│       ├── dashboard.slint
│       ├── downloads.slint
│       ├── completed.slint
│       └── settings.slint
├── src/
│   ├── main.rs
│   ├── app.rs
│   ├── commands.rs
│   ├── state.rs
│   ├── config.rs
│   ├── domain/
│   │   ├── mod.rs
│   │   ├── download.rs
│   │   ├── download_state.rs
│   │   └── errors.rs
│   ├── engine/
│   │   ├── mod.rs
│   │   ├── downloader.rs
│   │   ├── http_client.rs
│   │   ├── file_writer.rs
│   │   ├── resume.rs
│   │   ├── retry.rs
│   │   └── scheduler.rs
│   ├── persistence/
│   │   ├── mod.rs
│   │   ├── database.rs
│   │   ├── migrations.rs
│   │   └── download_repository.rs
│   ├── platform/
│   │   ├── mod.rs
│   │   ├── filesystem.rs
│   │   └── integration.rs
│   └── utils/
│       ├── mod.rs
│       ├── formatting.rs
│       └── validation.rs
├── tests/
│   ├── download_tests.rs
│   ├── resume_tests.rs
│   └── persistence_tests.rs
└── .github/
    └── workflows/
        ├── ci.yml
        └── release.yml
```

This structure is a logical organization, not a requirement to create every file immediately.

Create modules incrementally as their responsibilities become necessary.

---

## 5. Download Domain Model

A download is represented by a stable identifier and persistent metadata.

Conceptual model:

```rust
struct Download {
    id: DownloadId,
    url: Url,
    file_name: String,
    /// `true` when the user supplied the file name explicitly, so a server
    /// `Content-Disposition` suggestion must not override it.
    file_name_custom: bool,
    destination: PathBuf,
    total_bytes: Option<u64>,
    downloaded_bytes: u64,
    state: DownloadState,
    etag: Option<String>,
    last_modified: Option<String>,
    error_message: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}
```

The implementation may use different types if they provide better correctness or simpler integration.

### Download States

```text
Queued
Preparing
Downloading
Pausing
Paused
Retrying
Completed
Failed
Cancelled
```

State transitions must be explicit and validated.

A completed download must not transition back to downloading unless a new download operation is created.

---

## 6. Download Engine

The engine must use streaming rather than loading complete files into memory.

### Initial Requirements

- HTTP and HTTPS.
- Redirect handling.
- Content-Length detection.
- Streaming file writes.
- Configurable concurrent download count.
- Configurable connection timeout.
- Configurable retry policy.
- Cancellation support.
- Pause and resume.
- Persistent recovery metadata.

### Resume Strategy

Resume must use HTTP Range requests when supported by the server.

Before resuming, the engine must verify that the remote resource is compatible with the previously stored download.

Relevant HTTP metadata includes:

- ETag.
- Last-Modified.
- Content-Length.
- Accept-Ranges.

If the resource changed or the server does not support range requests, the application must safely restart the download rather than corrupting the file.

### Multi-Connection Downloads

Multi-connection downloading is an optional advanced feature.

It must only be enabled when:

- The server supports range requests.
- The resource size is known.
- The resource supports consistent range responses.
- Segment boundaries can be managed safely.

The initial implementation should prioritize a reliable single-stream downloader.

---

## 7. Memory and Performance Strategy

Performance is a primary architectural requirement.

### Rules

1. Use streaming HTTP responses.
2. Avoid loading complete files into memory.
3. Use bounded channels for communication.
4. Avoid unbounded task creation.
5. Limit concurrent downloads.
6. Limit the number of active connections per download.
7. Avoid unnecessary cloning of large data.
8. Keep UI updates independent of disk write frequency.
9. Avoid excessive database writes.
10. Avoid unnecessary background polling.
11. Use optimized release builds.
12. Benchmark before introducing low-level optimizations.

Progress updates should be coalesced and sent at a reasonable interval.

The GUI must not receive a progress event for every individual network chunk.

### Performance Metrics

The project must track:

- Idle memory usage.
- Memory usage during active downloads.
- Peak memory usage.
- Startup time.
- Binary size.
- CPU usage.
- Download throughput.
- UI responsiveness.

Performance claims must be supported by reproducible measurements.

---

## 8. Database

SQLite stores download metadata.

The database must not store downloaded file contents.

### Initial Schema

```sql
CREATE TABLE downloads (
    id TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    file_name TEXT NOT NULL,
    destination TEXT NOT NULL,
    total_bytes INTEGER,
    downloaded_bytes INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL,
    etag TEXT,
    last_modified TEXT,
    error_message TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    file_name_custom INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_downloads_state ON downloads(state);
CREATE INDEX idx_downloads_created_at ON downloads(created_at DESC);
```

Database migrations must be versioned.

The application must recover safely if it exits unexpectedly.

Database access must not block the UI thread.

---

## 9. UI Design

The application uses a Modern Dark UI.

### Design Principles

- Minimal visual clutter.
- Clear hierarchy.
- Consistent spacing.
- Native desktop behavior.
- High readability.
- Accessible contrast.
- Restrained use of accent colors.
- No unnecessary animations.
- Responsive window layout.

### Main Navigation

- Dashboard
- Downloads
- Queue
- Completed
- Failed
- Settings

### Dashboard

The dashboard should display:

- Active downloads.
- Current aggregate download speed.
- Completed downloads.
- Queue status.
- Recent activity.

### Download Item

Each download item should display:

- File name.
- Source hostname.
- File size.
- Download progress.
- Current speed.
- Estimated remaining time.
- Current state.
- Pause or resume action.
- Cancel action.
- Open file action when completed.

The interface must remain responsive during heavy download activity.

---

## 10. Cross-Platform Requirements

The application must support:

- Windows 10 and Windows 11.
- Linux desktop environments.

The first Linux release should target a documented baseline.

Platform-specific functionality must be isolated.

### Linux

- Respect XDG directories.
- Support standard Linux filesystem paths.
- Document required system libraries.
- Provide an AppImage or another practical distribution format.

### Windows

- Use appropriate application data directories.
- Support standard Windows paths.
- Provide a portable build or installer.
- Handle filesystem path differences correctly.

Do not hardcode platform-specific paths.

---

## 11. Security

The application must:

- Validate URLs.
- Handle redirects safely.
- Avoid shell execution for downloaded files.
- Avoid automatic execution of downloaded content.
- Sanitize suggested filenames.
- Avoid path traversal.
- Handle TLS verification securely.
- Never disable certificate verification by default.
- Avoid storing credentials in plaintext.
- Avoid exposing sensitive URLs in logs.

The application should warn users before opening downloaded executable files.

---

## 12. Testing

### Unit Tests

- Download state transitions.
- Filename validation.
- URL validation.
- Progress calculations.
- Retry policy.
- Range calculations.

### Integration Tests

- Successful download.
- Interrupted download.
- Resume operation.
- Server without range support.
- Server with unknown content length.
- HTTP errors.
- Redirects.
- Database recovery.

Tests should use local test servers rather than relying on external websites.

### Cross-Platform CI

CI must run on:

- Windows.
- Linux.

The CI pipeline should include:

- Formatting.
- Clippy.
- Unit tests.
- Integration tests.
- Release build checks.

---

## 13. Definition of Done

A feature is complete only when:

- It has a clear specification.
- Its implementation follows the architecture.
- It has appropriate tests.
- It passes formatting and linting.
- It works on supported platforms.
- It handles errors correctly.
- It does not introduce unnecessary dependencies.
- Its documentation is updated.
- Its performance impact is understood.

CNA-DM must prioritize correctness, reliability, maintainability, and measurable performance over feature count.
