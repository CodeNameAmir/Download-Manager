use crate::engine::http_client::RemoteMetadata;

/// Decision on whether an interrupted download can be resumed or must restart from byte 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeDecision {
    ResumeFrom(u64),
    RestartFromZero,
}

/// Evaluates whether a partial download on disk can safely resume from `existing_bytes`
/// against the freshly probed `remote` metadata.
pub fn evaluate_resume(
    existing_bytes: u64,
    stored_etag: Option<&str>,
    stored_last_modified: Option<&str>,
    stored_total: Option<u64>,
    remote: &RemoteMetadata,
) -> ResumeDecision {
    if existing_bytes == 0 || !remote.accept_ranges {
        return ResumeDecision::RestartFromZero;
    }

    if let (Some(stored), Some(current)) = (stored_etag, remote.etag.as_deref()) {
        if stored != current {
            return ResumeDecision::RestartFromZero;
        }
    }

    if let (Some(stored), Some(current)) = (stored_last_modified, remote.last_modified.as_deref()) {
        if stored != current {
            return ResumeDecision::RestartFromZero;
        }
    }

    if let (Some(stored), Some(current)) = (stored_total, remote.content_length) {
        if stored != current {
            return ResumeDecision::RestartFromZero;
        }
    }

    if let Some(total) = remote.content_length {
        if existing_bytes >= total {
            return ResumeDecision::RestartFromZero;
        }
    }

    ResumeDecision::ResumeFrom(existing_bytes)
}

/// Formats an HTTP `Range` header value (`bytes=start-` or `bytes=start-end`).
pub fn byte_range_header(start: u64, end_inclusive: Option<u64>) -> String {
    match end_inclusive {
        Some(end) => format!("bytes={start}-{end}"),
        None => format!("bytes={start}-"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta_with_ranges(
        total: Option<u64>,
        etag: Option<&str>,
        lm: Option<&str>,
    ) -> RemoteMetadata {
        RemoteMetadata {
            content_length: total,
            accept_ranges: true,
            etag: etag.map(str::to_string),
            last_modified: lm.map(str::to_string),
            suggested_filename: None,
        }
    }

    #[test]
    fn restarts_when_existing_bytes_is_zero() {
        let remote = meta_with_ranges(Some(1000), Some("\"v1\""), None);
        assert_eq!(
            evaluate_resume(0, Some("\"v1\""), None, Some(1000), &remote),
            ResumeDecision::RestartFromZero
        );
    }

    #[test]
    fn restarts_when_ranges_not_accepted() {
        let mut remote = meta_with_ranges(Some(1000), Some("\"v1\""), None);
        remote.accept_ranges = false;
        assert_eq!(
            evaluate_resume(500, Some("\"v1\""), None, Some(1000), &remote),
            ResumeDecision::RestartFromZero
        );
    }

    #[test]
    fn restarts_when_etag_differs() {
        let remote = meta_with_ranges(Some(1000), Some("\"v2\""), None);
        assert_eq!(
            evaluate_resume(500, Some("\"v1\""), None, Some(1000), &remote),
            ResumeDecision::RestartFromZero
        );
    }

    #[test]
    fn restarts_when_last_modified_differs() {
        let remote = meta_with_ranges(Some(1000), None, Some("Tue, 02 Jan 2024 00:00:00 GMT"));
        assert_eq!(
            evaluate_resume(
                500,
                None,
                Some("Mon, 01 Jan 2024 00:00:00 GMT"),
                Some(1000),
                &remote
            ),
            ResumeDecision::RestartFromZero
        );
    }

    #[test]
    fn restarts_when_total_length_differs() {
        let remote = meta_with_ranges(Some(2000), Some("\"v1\""), None);
        assert_eq!(
            evaluate_resume(500, Some("\"v1\""), None, Some(1000), &remote),
            ResumeDecision::RestartFromZero
        );
    }

    #[test]
    fn restarts_when_existing_exceeds_or_equals_total() {
        let remote = meta_with_ranges(Some(1000), Some("\"v1\""), None);
        assert_eq!(
            evaluate_resume(1000, Some("\"v1\""), None, Some(1000), &remote),
            ResumeDecision::RestartFromZero
        );
        assert_eq!(
            evaluate_resume(1200, Some("\"v1\""), None, Some(1000), &remote),
            ResumeDecision::RestartFromZero
        );
    }

    #[test]
    fn resumes_when_all_validators_match() {
        let remote = meta_with_ranges(
            Some(1000),
            Some("\"v1\""),
            Some("Mon, 01 Jan 2024 00:00:00 GMT"),
        );
        assert_eq!(
            evaluate_resume(
                400,
                Some("\"v1\""),
                Some("Mon, 01 Jan 2024 00:00:00 GMT"),
                Some(1000),
                &remote
            ),
            ResumeDecision::ResumeFrom(400)
        );
    }

    #[test]
    fn resumes_when_validators_missing_on_one_side() {
        let remote = meta_with_ranges(None, None, None);
        assert_eq!(
            evaluate_resume(256, Some("\"v1\""), None, Some(1000), &remote),
            ResumeDecision::ResumeFrom(256)
        );
    }

    #[test]
    fn formats_byte_range_headers() {
        assert_eq!(byte_range_header(0, None), "bytes=0-");
        assert_eq!(byte_range_header(1024, None), "bytes=1024-");
        assert_eq!(byte_range_header(0, Some(511)), "bytes=0-511");
    }
}
