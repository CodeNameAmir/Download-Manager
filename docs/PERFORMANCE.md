# CNA-DM — Performance Targets & Benchmarking Guide

Performance is a first-class architectural requirement in **CNA-DM**. Every optimization must be justified by reproducible measurements.

---

## 1. Performance Targets

| Metric | Target | Notes |
|---|---|---|
| **Idle Memory (RSS)** | `< 25 MB` | App open on Dashboard with no active transfers |
| **Active Download Memory (RSS)** | `< 45 MB` | 3 concurrent streaming downloads active |
| **Peak Memory** | Bounded (`O(concurrency)`) | Independent of total file size (e.g. 10 GB file uses same RAM as 10 MB) |
| **Cold Startup Time** | `< 300 ms` | Process launch to first rendered Slint frame |
| **Release Binary Size** | `< 15 MB` | Stripped release binary (`lto = "thin"`, `strip = true`, `opt-level = 3`) |
| **Idle CPU Usage** | `~ 0%` | Zero background polling loops when idle |
| **Active CPU Usage** | `< 5%` (single core) | During 100 MB/s+ streaming transfer on modern desktop CPU |
| **UI Frame Responsiveness** | `>= 60 FPS` | Smooth scrolling/interaction during heavy downloads |

*(Targets apply to optimized `--release` builds on baseline Linux and Windows 10/11 desktop hardware.)*

---

## 2. Architectural Rules for Performance

1. **Streaming Only:** Read HTTP responses in bounded chunks and stream directly to `tokio::fs::File` / buffered writer. Never collect response bodies into `Vec<u8>`.
2. **Bounded Channels:** Use `tokio::sync::mpsc::channel(capacity)` with explicit backpressure rather than `unbounded_channel()`.
3. **Coalesced Progress Updates:**
   - Network tasks emit raw byte deltas or atomic counters.
   - A coalescing loop/timer aggregates speed (EMA/windowed), ETA, and byte totals and pushes UI snapshots at a fixed interval (**100ms–200ms**, i.e., 5–10 Hz).
   - The Slint UI never receives a message per network chunk.
4. **Coalesced Database Writes:**
   - Persist metadata on state transitions (`Queued`, `Downloading`, `Paused`, `Completed`, `Failed`) and periodically (e.g., every 2–5 seconds) for `downloaded_bytes`, never on every 16 KB chunk.
5. **No Background Polling:** Use async notifications (`Notify`, `mpsc`, `watch`) instead of `sleep` polling loops when idle.
6. **Minimal Allocations:** Avoid cloning large structs or strings inside hot transfer loops.

---

## 3. Benchmarking & Profiling Guide

### Build Release Binary
```bash
cargo build --release
```

### Measure Binary Size
- **Linux:** `ls -lh target/release/cna-dm`
- **Windows (PowerShell):** `(Get-Item target\release\cna-dm.exe).Length / 1MB`

### Measure Memory Usage (RSS)
- **Linux:**
  ```bash
  /usr/bin/time -v ./target/release/cna-dm
  # or while running:
  ps -o pid,rss,vsz,comm -p $(pgrep cna-dm)
  ```
- **Windows (PowerShell):**
  ```powershell
  Get-Process cna-dm | Select-Object Name, WorkingSet64, PrivateMemorySize64
  ```

### Measure Throughput & CPU
1. Start a local HTTP test server serving a large static payload (e.g., 1 GB zero-filled or random file over `127.0.0.1`) to eliminate external internet variance.
2. Enqueue 1 to 3 concurrent downloads in CNA-DM.
3. Record wall-clock transfer duration, CPU utilization (`pidstat` / Task Manager), and RSS.

### Profiling Tools
- **Linux:** `perf`, `cargo-flamegraph`, `heaptrack`, `valgrind --tool=massif`
- **Windows:** Windows Performance Recorder (WPR) / Analyzer, Visual Studio Diagnostic Tools
- **Binary Bloat:** `cargo bloat --release --crates`
