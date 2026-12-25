//! Human-readable formatting shared by the UI.

/// Formats a byte count with binary units: `512 B`, `12.4 KiB`, `2.1 GiB`.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];

    if bytes < 1024 {
        return format!("{bytes} B");
    }

    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    // 1023.95 would print as "1024.0", so move to the next unit instead.
    while value >= 1023.95 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Status line for a pane: `12 items`, or `3 of 12 selected (4.5 KiB)`
/// when something is selected. `bytes` counts only entries with a known size.
pub fn selection_summary(selected: u32, total: u32, bytes: u64) -> String {
    if selected == 0 {
        return match total {
            1 => "1 item".into(),
            n => format!("{n} items"),
        };
    }
    if bytes == 0 {
        format!("{selected} of {total} selected")
    } else {
        format!("{selected} of {total} selected ({})", format_size(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::{format_size, selection_summary};

    #[test]
    fn small_sizes_are_in_bytes() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
    }

    #[test]
    fn larger_sizes_use_binary_units() {
        assert_eq!(format_size(1024), "1.0 KiB");
        assert_eq!(format_size(1536), "1.5 KiB");
        assert_eq!(format_size(12_700), "12.4 KiB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024 / 2), "1.5 GiB");
    }

    #[test]
    fn never_prints_1024_of_a_unit() {
        assert_eq!(format_size(1024 * 1024 - 1), "1.0 MiB");
        assert_eq!(format_size(u64::MAX), "16.0 EiB");
    }

    #[test]
    fn summary_without_selection_counts_items() {
        assert_eq!(selection_summary(0, 0, 0), "0 items");
        assert_eq!(selection_summary(0, 1, 0), "1 item");
        assert_eq!(selection_summary(0, 10, 0), "10 items");
    }

    #[test]
    fn summary_with_selection_adds_known_size() {
        assert_eq!(selection_summary(2, 10, 0), "2 of 10 selected");
        assert_eq!(selection_summary(3, 10, 1536), "3 of 10 selected (1.5 KiB)");
    }
}
