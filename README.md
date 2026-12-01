# CNA-DM (CNA Download Manager)

A lightweight, native, cross-platform download manager built with **Rust** and **Slint**, designed for low memory usage, fast startup, reliable HTTP/HTTPS transfers, and a Modern Dark desktop interface.

## Features

- **Native Cross-Platform GUI:** Built with Slint for responsive performance on Windows 10/11 and Linux without web-runtime overhead.
- **Reliable Streaming Downloads:** Async HTTP/HTTPS transfers using `tokio` and `reqwest` with `rustls-tls` and streaming disk writes.
- **Multi-Connection Downloads:** Optional segmented transfers over multiple HTTP `Range` connections for large, range-capable files.
- **Pause, Resume & Recovery:** Safe HTTP `Range` request resumption verified against `ETag`, `Last-Modified`, `Content-Length`, and `Accept-Ranges`, with automatic fallback to clean restart when incompatible.
- **Concurrent Queue Management:** Configurable concurrency limits, exponential-backoff retries, and explicit, validated download state transitions.
- **Persistent Metadata:** Versioned SQLite storage (`rusqlite`) for download state, queue history, and crash recovery.
- **Modern Dark UI:** Clean navigation across Dashboard, Downloads, Queue, Completed, Failed, and Settings views with coalesced progress updates.
- **Security-First Defaults:** URL validation, filename sanitization, path traversal prevention, TLS verification enabled by default, and no automatic execution of downloaded files.

## Architecture Summary

CNA-DM follows a strict 5-layer architecture (see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for full details):

1. **Presentation (`ui/`):** Slint components and pages. Never performs HTTP, database, or filesystem operations directly.
2. **Application Layer (`src/app.rs`, `src/commands.rs`, `src/state.rs`):** Coordinates UI commands, application state, queue scheduling, and lifecycle.
3. **Download Engine (`src/engine/`):** Independent of Slint. Handles streaming HTTP/HTTPS requests, file writing, pause/resume, retries, and scheduling.
4. **Persistence (`src/persistence/`):** SQLite database, versioned migrations, and repository abstractions for metadata and crash recovery.
5. **Platform Integration (`src/platform/`):** Isolated OS-specific behavior including native file dialogs (`rfd`), XDG/AppData directories (`directories`), and opening files or destination folders (`open`).

## Prerequisites & System Libraries

### Common
- **Rust Toolchain:** Stable Rust (edition 2021) via [rustup](https://rustup.rs/).

### Linux (Ubuntu / Debian)
Slint and native file dialogs (`rfd` / GTK or XDG Desktop Portal) require system development libraries on Linux:

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential \
  pkg-config \
  libfontconfig1-dev \
  libfreetype6-dev \
  libxkbcommon-dev \
  libxkbcommon-x11-dev \
  libwayland-dev \
  libx11-dev \
  libxcb-shape0-dev \
  libxcb-xfixes0-dev \
  libgl1-mesa-dev \
  libegl1-mesa-dev \
  libgtk-3-dev
```

*(Note: `rusqlite` uses the `bundled` feature and `reqwest` uses `rustls-tls`, so system SQLite and OpenSSL development headers are not required.)*

### Windows 10 / 11
- Visual Studio Build Tools (MSVC C++ build tools) or full Visual Studio with the "Desktop development with C++" workload.
- No additional external runtime libraries are required.

## Build, Run & Test

### Build (Debug)
```bash
cargo build
```

### Build (Release)
```bash
cargo build --release
```
The optimized binary is written to `target/release/cna-dm` (Linux) or `target/release/cna-dm.exe` (Windows).

### Run
```bash
cargo run
```

### Format, Lint & Test
```bash
# Check formatting
cargo fmt --check

# Run Clippy with warnings treated as errors
cargo clippy --all-targets -- -D warnings

# Run unit and integration tests
cargo test
```

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Requirements](docs/REQUIREMENTS.md)
- [Roadmap](docs/ROADMAP.md)
- [UI Guidelines](docs/UI_GUIDELINES.md)
- [Performance Targets & Benchmarking](docs/PERFORMANCE.md)
- [Contributing](CONTRIBUTING.md)
- [Changelog](CHANGELOG.md)

## License

Licensed under the MIT License. See [LICENSE](LICENSE) for details.
