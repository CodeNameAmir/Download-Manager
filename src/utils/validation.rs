use std::path::{Component, Path, PathBuf};

use crate::domain::errors::DomainError;

const MAX_FILENAME_BYTES: usize = 255;

const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "msi", "msix", "bat", "cmd", "ps1", "sh", "appimage", "deb", "rpm", "bin", "run", "vbs",
    "js", "scr", "lnk", "pif", "reg", "cpl",
];

/// Windows device names that cannot be used as file or directory names.
const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validates that `input` is a non-empty `http` or `https` URL with a valid host.
pub fn validate_url(input: &str) -> Result<url::Url, DomainError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(DomainError::InvalidUrl("URL cannot be empty".to_string()));
    }

    let parsed = url::Url::parse(trimmed).map_err(|e| DomainError::InvalidUrl(e.to_string()))?;

    match parsed.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(DomainError::InvalidUrl(format!(
                "unsupported URL scheme '{scheme}'; only http and https are allowed"
            )));
        }
    }

    if !parsed.has_host() || parsed.host_str().is_none_or(|h| h.is_empty()) {
        return Err(DomainError::InvalidUrl(
            "URL must contain a valid host".to_string(),
        ));
    }

    Ok(parsed)
}

/// Returns a redacted copy of `url` safe for logging by stripping credentials and query parameters.
pub fn redact_url_for_logging(url: &url::Url) -> String {
    let mut redacted = url.clone();
    let _ = redacted.set_username("");
    let _ = redacted.set_password(None);
    redacted.set_query(None);
    redacted.to_string()
}

/// Replaces any occurrence of `url` (including its query string and credentials)
/// inside `message` with the redacted form, so error text can be logged, persisted,
/// or shown in the UI without leaking tokens.
pub fn redact_url_in_message(message: &str, url: &url::Url) -> String {
    let full = url.as_str();
    let redacted = redact_url_for_logging(url);
    if full.is_empty() || full == redacted {
        return message.to_owned();
    }
    message.replace(full, &redacted)
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.']);
    WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

/// Sanitizes a filename by removing path separators, control characters, and Windows-reserved
/// characters, trimming whitespace/dots, rejecting `.` and `..`, and truncating to <= 255 bytes.
pub fn sanitize_filename(name: &str) -> Result<String, DomainError> {
    let trimmed_raw = name.trim();
    if trimmed_raw == "." || trimmed_raw == ".." {
        return Err(DomainError::InvalidFilename(format!(
            "reserved filename '{trimmed_raw}' is not allowed"
        )));
    }

    let filtered: String = trimmed_raw
        .chars()
        .filter(|&c| {
            !c.is_control() && !matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
        })
        .collect();

    let cleaned = filtered.trim_matches(|c: char| c.is_whitespace() || c == '.');

    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return Err(DomainError::InvalidFilename(
            "filename is empty after sanitization".to_string(),
        ));
    }

    // Windows treats device names like `CON.txt` as reserved; prefix them so the
    // download still succeeds instead of failing at file creation time.
    let cleaned = if is_windows_reserved_name(cleaned) {
        format!("_{cleaned}")
    } else {
        cleaned.to_string()
    };

    Ok(truncate_utf8_preserving_ext(&cleaned, MAX_FILENAME_BYTES))
}

fn truncate_utf8_preserving_ext(name: &str, max_bytes: usize) -> String {
    if name.len() <= max_bytes {
        return name.to_string();
    }

    if let Some(dot_idx) = name.rfind('.') {
        let ext = &name[dot_idx..];
        if ext.len() < max_bytes && dot_idx > 0 {
            let stem_budget = max_bytes - ext.len();
            let stem = truncate_utf8(&name[..dot_idx], stem_budget);
            if !stem.is_empty() {
                return format!("{stem}{ext}");
            }
        }
    }

    truncate_utf8(name, max_bytes).to_string()
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Resolves a safe destination path inside `dir` for `filename`, preventing path traversal.
pub fn resolve_safe_destination(dir: &Path, filename: &str) -> Result<PathBuf, DomainError> {
    let safe_name = sanitize_filename(filename)?;

    let mut components = Path::new(&safe_name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => {
            return Err(DomainError::PathTraversal(format!(
                "unsafe filename component: '{safe_name}'"
            )));
        }
    }

    let joined = dir.join(&safe_name);
    if !joined.starts_with(dir) {
        return Err(DomainError::PathTraversal(format!(
            "resolved path '{}' escapes destination directory",
            joined.display()
        )));
    }

    Ok(joined)
}

/// Extracts the last non-empty path segment from `url` as a sanitized filename, or `"download"`.
pub fn extract_filename_from_url(url: &url::Url) -> String {
    url.path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|s| !s.is_empty())
        .and_then(|s| sanitize_filename(s).ok())
        .unwrap_or_else(|| "download".to_string())
}

/// Returns `true` if `path` has a known executable or installer file extension.
pub fn is_executable_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            let lower = ext.to_ascii_lowercase();
            EXECUTABLE_EXTENSIONS.contains(&lower.as_str())
        })
}

/// Returns a filename that does not collide with an existing file or `.part` file in `dir`,
/// appending ` (1)`, ` (2)`, etc. before the extension when needed.
pub fn resolve_unique_filename(dir: &Path, filename: &str) -> String {
    let candidate_path = dir.join(filename);
    let candidate_part = dir.join(format!("{filename}.part"));
    if !candidate_path.exists() && !candidate_part.exists() {
        return filename.to_string();
    }

    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(filename);
    let ext = path.extension().and_then(|e| e.to_str());

    for idx in 1..=9999 {
        let next_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({idx}).{e}"),
            _ => format!("{stem} ({idx})"),
        };
        let next_path = dir.join(&next_name);
        let next_part = dir.join(format!("{next_name}.part"));
        if !next_path.exists() && !next_part.exists() {
            return next_name;
        }
    }

    filename.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_url_accepts_http_and_https() {
        let u1 = validate_url("https://example.com/file.zip").unwrap();
        assert_eq!(u1.scheme(), "https");

        let u2 = validate_url("  http://localhost:8080/a/b?x=1  ").unwrap();
        assert_eq!(u2.scheme(), "http");
        assert_eq!(u2.host_str(), Some("localhost"));
    }

    #[test]
    fn validate_url_rejects_invalid_or_unsupported() {
        assert!(validate_url("").is_err());
        assert!(validate_url("   ").is_err());
        assert!(validate_url("not a url").is_err());
        assert!(validate_url("ftp://example.com/file.zip").is_err());
        assert!(validate_url("file:///etc/passwd").is_err());
        assert!(validate_url("javascript:alert(1)").is_err());
        assert!(validate_url("https://").is_err());
    }

    #[test]
    fn redact_url_strips_credentials_and_query() {
        let url =
            url::Url::parse("https://user:secret@example.com/path/file.bin?token=abc&sig=123#frag")
                .unwrap();
        let redacted = redact_url_for_logging(&url);
        assert!(!redacted.contains("user"));
        assert!(!redacted.contains("secret"));
        assert!(!redacted.contains("token"));
        assert!(!redacted.contains("abc"));
        assert!(redacted.starts_with("https://example.com/path/file.bin"));
    }

    #[test]
    fn redact_url_in_message_removes_tokens() {
        let url =
            url::Url::parse("https://example.com/file.bin?token=secret123").expect("valid url");
        let message =
            "error sending request for url (https://example.com/file.bin?token=secret123)";
        let sanitized = redact_url_in_message(message, &url);
        assert!(!sanitized.contains("secret123"));
        assert!(sanitized.contains("https://example.com/file.bin"));

        // A message that does not mention the URL is returned unchanged.
        assert_eq!(redact_url_in_message("timed out", &url), "timed out");
    }

    #[test]
    fn sanitize_filename_cleans_and_validates() {
        assert_eq!(sanitize_filename("report.pdf").unwrap(), "report.pdf");
        assert_eq!(
            sanitize_filename("  ..my<file>:name|?.txt. ").unwrap(),
            "myfilename.txt"
        );
        assert_eq!(
            sanitize_filename("dir/sub\\file\x00name.zip").unwrap(),
            "dirsubfilename.zip"
        );

        assert!(sanitize_filename("").is_err());
        assert!(sanitize_filename("   ").is_err());
        assert!(sanitize_filename(".").is_err());
        assert!(sanitize_filename("..").is_err());
        assert!(sanitize_filename("...").is_err());
        assert!(sanitize_filename("///").is_err());
    }

    #[test]
    fn sanitize_filename_prefixes_windows_reserved_names() {
        assert_eq!(sanitize_filename("CON").unwrap(), "_CON");
        assert_eq!(sanitize_filename("con.txt").unwrap(), "_con.txt");
        assert_eq!(sanitize_filename("NUL.tar.gz").unwrap(), "_NUL.tar.gz");
        assert_eq!(sanitize_filename("COM1.log").unwrap(), "_COM1.log");
        assert_eq!(sanitize_filename("lpt9").unwrap(), "_lpt9");
        // Non-reserved lookalikes are untouched.
        assert_eq!(sanitize_filename("console.txt").unwrap(), "console.txt");
        assert_eq!(sanitize_filename("COM10.txt").unwrap(), "COM10.txt");
    }

    #[test]
    fn sanitize_filename_truncates_utf8_safely() {
        let long_stem = "é".repeat(200); // 400 bytes
        let input = format!("{long_stem}.tar.gz");
        let sanitized = sanitize_filename(&input).unwrap();
        assert!(sanitized.len() <= 255);
        assert!(sanitized.ends_with(".gz"));
        assert!(std::str::from_utf8(sanitized.as_bytes()).is_ok());
    }

    #[test]
    fn resolve_safe_destination_joins_safely() {
        let dir = Path::new("/tmp/downloads");
        let resolved = resolve_safe_destination(dir, "archive.zip").unwrap();
        assert_eq!(resolved, PathBuf::from("/tmp/downloads/archive.zip"));

        assert!(resolve_safe_destination(dir, "..").is_err());
        assert!(resolve_safe_destination(dir, ".").is_err());
        assert!(resolve_safe_destination(dir, "").is_err());
    }

    #[test]
    fn extract_filename_from_url_handles_paths_and_fallbacks() {
        let u1 = url::Url::parse("https://example.com/releases/v1.0/app.tar.gz?dl=1").unwrap();
        assert_eq!(extract_filename_from_url(&u1), "app.tar.gz");

        let u2 = url::Url::parse("https://example.com/").unwrap();
        assert_eq!(extract_filename_from_url(&u2), "download");

        let u3 = url::Url::parse("https://example.com").unwrap();
        assert_eq!(extract_filename_from_url(&u3), "download");
    }

    #[test]
    fn is_executable_file_detects_extensions_case_insensitively() {
        for name in [
            "setup.exe",
            "installer.MSI",
            "script.sh",
            "tool.AppImage",
            "pkg.deb",
            "pkg.rpm",
            "run.ps1",
            "batch.BAT",
            "cmd.cmd",
            "app.bin",
            "install.run",
            "macro.vbs",
            "script.js",
            "screensaver.scr",
            "shortcut.lnk",
            "program.pif",
            "registry.reg",
            "control.cpl",
            "installer.msix",
        ] {
            assert!(
                is_executable_file(Path::new(name)),
                "expected {name} to be executable"
            );
        }

        for name in ["archive.zip", "document.pdf", "image.png", "no_ext"] {
            assert!(
                !is_executable_file(Path::new(name)),
                "expected {name} not to be executable"
            );
        }
    }

    #[test]
    fn resolve_unique_filename_avoids_collisions() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            resolve_unique_filename(dir.path(), "archive.zip"),
            "archive.zip"
        );

        std::fs::write(dir.path().join("archive.zip"), b"existing").unwrap();
        assert_eq!(
            resolve_unique_filename(dir.path(), "archive.zip"),
            "archive (1).zip"
        );

        std::fs::write(dir.path().join("archive (1).zip.part"), b"partial").unwrap();
        assert_eq!(
            resolve_unique_filename(dir.path(), "archive.zip"),
            "archive (2).zip"
        );
    }
}
