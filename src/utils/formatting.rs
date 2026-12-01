/// Formats a byte count into a human-readable string (`B`, `KB`, `MB`, `GB`, `TB`).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    const STEP: f64 = 1024.0;

    if bytes < 1024 {
        return format!("{bytes} B");
    }

    let mut value = bytes as f64;
    let mut unit_idx = 0;
    while value >= STEP && unit_idx < UNITS.len() - 1 {
        value /= STEP;
        unit_idx += 1;
    }

    format!("{value:.2} {}", UNITS[unit_idx])
}

/// Formats a transfer speed in bytes per second into a human-readable string (e.g. `1.25 MB/s`).
pub fn format_speed(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 B/s".to_string();
    }

    const UNITS: [&str; 5] = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
    const STEP: f64 = 1024.0;

    if bytes_per_sec < STEP {
        return format!("{:.0} B/s", bytes_per_sec);
    }

    let mut value = bytes_per_sec;
    let mut unit_idx = 0;
    while value >= STEP && unit_idx < UNITS.len() - 1 {
        value /= STEP;
        unit_idx += 1;
    }

    format!("{value:.2} {}", UNITS[unit_idx])
}

/// Formats an estimated time remaining in seconds (e.g. `45s`, `2m 15s`, `1h 04m`, or `--`).
pub fn format_eta(seconds: Option<u64>) -> String {
    match seconds {
        None => "--".to_string(),
        Some(s) if s < 60 => format!("{s}s"),
        Some(s) if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        Some(s) => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.00 KB");
        assert_eq!(format_bytes(1536), "1.50 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.00 MB");
        assert_eq!(format_bytes(5 * 1024 * 1024 * 1024), "5.00 GB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024 * 1024), "2.00 TB");
    }

    #[test]
    fn format_speed_units_and_edge_cases() {
        assert_eq!(format_speed(0.0), "0 B/s");
        assert_eq!(format_speed(-5.0), "0 B/s");
        assert_eq!(format_speed(f64::NAN), "0 B/s");
        assert_eq!(format_speed(f64::INFINITY), "0 B/s");
        assert_eq!(format_speed(500.0), "500 B/s");
        assert_eq!(format_speed(1.25 * 1024.0 * 1024.0), "1.25 MB/s");
    }

    #[test]
    fn format_eta_ranges() {
        assert_eq!(format_eta(None), "--");
        assert_eq!(format_eta(Some(0)), "0s");
        assert_eq!(format_eta(Some(45)), "45s");
        assert_eq!(format_eta(Some(135)), "2m 15s");
        assert_eq!(format_eta(Some(3840)), "1h 04m");
    }
}
