# Contributing to CNA-DM

Thank you for your interest in contributing to **CNA-DM**! We prioritize correctness, reliability, maintainability, and measurable performance.

## Getting Started

1. Fork and clone the repository.
2. Review [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md) to understand the 5-layer architecture and design goals.
3. Ensure your local environment has the prerequisites listed in [README.md](README.md).
4. Verify the baseline build and test suite pass:
   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```

## Architectural Boundaries

All contributions must respect the 5-layer boundaries:

- **Presentation (`ui/`)** must never perform HTTP requests, file I/O, or SQLite queries directly.
- **Application Layer** bridges the GUI and the download engine via bounded channels and typed commands.
- **Download Engine (`src/engine/`)** must remain completely independent of Slint.
- **Persistence (`src/persistence/`)** must never block the UI thread and must use versioned migrations for schema changes.
- **Platform Integration (`src/platform/`)** must isolate Windows/Linux-specific behavior behind clean interfaces.

## Code Style & Quality Standards

- **Formatting:** All Rust code must pass `cargo fmt --check`.
- **Linting:** All targets must pass `cargo clippy --all-targets -- -D warnings` with zero warnings.
- **Error Handling:**
  - Use `thiserror` for typed domain/engine/persistence errors and `anyhow` only at the top-level application boundary where appropriate.
  - Propagate errors with `Result` and `?`.
  - **Never use `.unwrap()` or `.expect()` in production code.** (Allowed only in `#[cfg(test)]` tests.)
- **State Modeling:** Model states as enums with explicit, validated transitions.
- **Dependencies:** Avoid adding new crates unless necessary; prefer mature, minimal-overhead dependencies or the standard library.
- **Security:** Never disable TLS certificate verification by default, always sanitize suggested filenames, prevent path traversal, and avoid logging sensitive URLs or credentials.
- **Documentation:** Add concise docstrings to public types, traits, and functions, and keep `docs/` updated when behavior or architecture changes.

## Testing Guidelines

- Every new module should include unit tests in `#[cfg(test)] mod tests`.
- Integration tests in `tests/` must use local test servers rather than external websites so tests remain deterministic and offline-safe.
- Cover edge cases: invalid state transitions, path traversal attempts, missing `Content-Length`, missing `Accept-Ranges`, HTTP errors, redirects, and database recovery.

## Pull Request Checklist

Before opening a pull request, verify:

- [ ] Code follows the 5-layer architecture and module boundaries.
- [ ] `cargo fmt --check` passes.
- [ ] `cargo clippy --all-targets -- -D warnings` passes.
- [ ] `cargo test` passes with new unit/integration tests covering your changes.
- [ ] No `.unwrap()` or `.expect()` was added to non-test code.
- [ ] Relevant documentation (`README.md`, `docs/`, `CHANGELOG.md`) is updated if applicable.
- [ ] PR description clearly explains the problem, solution, and any performance impact.
