# AGENTS.md — Repository Rules for AI Agents

This file defines mandatory engineering rules for AI coding agents working in the **CNA-DM** (`cna-dm`) repository.

## 1. 5-Layer Architecture Boundaries

CNA-DM enforces a strict five-layer architecture (see `docs/ARCHITECTURE.md`):

1. **Layer 1: Presentation (`ui/`)**
   - Slint UI components, models, and pages only.
   - **NEVER** perform HTTP requests, filesystem operations, or SQLite database queries from the UI layer.
   - Receive coalesced progress snapshots from the Application layer; do not process raw per-chunk network events.

2. **Layer 2: Application (`src/app.rs`, `src/commands.rs`, `src/state.rs`, `src/config.rs`)**
   - Coordinates UI commands, application state, queue scheduling, recovery, and lifecycle.
   - Bridges Presentation and Download Engine using **bounded** channels.

3. **Layer 3: Download Engine (`src/engine/`)**
   - Handles HTTP/HTTPS streaming, file writing, pause/resume (`Range` + `ETag`/`Last-Modified` validation), retries, and scheduling.
   - **MUST remain completely independent of Slint** (no `slint` imports or UI types).
   - Must stream responses to disk; never buffer entire files in memory.

4. **Layer 4: Persistence (`src/persistence/`)**
   - Manages SQLite connection, versioned migrations, and download metadata repositories.
   - Must not store downloaded file contents.
   - Must never block the UI thread.

5. **Layer 5: Platform Integration (`src/platform/`)**
   - Isolates OS-specific behavior (file dialogs, opening files/folders, XDG/AppData paths).
   - Never hardcode platform-specific paths.

## 2. Rust Coding Rules

- **No `.unwrap()` or `.expect()` in production code.** Always return `Result` and propagate errors with `?`. (`.unwrap()` / `.expect()` are only permitted inside `#[cfg(test)]` modules and `tests/`.)
- **Typed Errors:** Use `thiserror` for structured error types in domain, engine, persistence, and platform modules.
- **Explicit State Machines:** Model download lifecycle states as enums (`DownloadState`) with explicit, validated transition methods. Never allow invalid transitions (e.g., `Completed -> Downloading`).
- **Bounded Resources:** Use bounded channels, limit concurrent downloads, avoid unbounded task spawning, and coalesce UI/DB updates.
- **Security:**
  - Validate URLs before starting downloads.
  - Sanitize suggested filenames and prevent path traversal.
  - Never disable TLS certificate verification by default.
  - Never auto-execute downloaded files or use shell execution to open them.
  - Avoid logging sensitive URLs or credentials.
- **Minimal Dependencies:** Do not add crates to `Cargo.toml` if a small, clean standard-library implementation suffices.

## 3. Testing & Verification Requirements

- Every new module must include comprehensive unit tests in `#[cfg(test)] mod tests`.
- Integration tests (`tests/`) must use local mock/test servers rather than external network URLs.
- Before considering any task complete, run and verify:
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`

## 4. Scope & Documentation Discipline

- Keep changes focused on the assigned task and files.
- Do not modify unrelated documentation or architectural invariants without explicit instruction.
- Update `docs/` when changing public behavior, requirements, or performance characteristics.
