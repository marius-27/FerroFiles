//! Human-readable formatting shared by the UI.

use crate::operations::{JobReport, Outcome, Progress};
use crate::search::{MAX_RESULTS, SearchSummary};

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

/// Permission bits as `ls` shows them, then in octal: `rwxr-xr-x (755)`.
/// Special bits appear in place of `x`: `s` (set user/group ID), `t`
/// (sticky); upper case when the `x` itself is not set.
pub fn permissions(mode: u32) -> String {
    let mut text = String::with_capacity(9);
    for (shift, special, letter) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let bits = mode >> shift;
        text.push(if bits & 4 != 0 { 'r' } else { '-' });
        text.push(if bits & 2 != 0 { 'w' } else { '-' });
        text.push(match (mode & special != 0, bits & 1 != 0) {
            (false, false) => '-',
            (false, true) => 'x',
            (true, true) => letter,
            (true, false) => letter.to_ascii_uppercase(),
        });
    }
    format!("{text} ({:03o})", mode & 0o7777)
}

/// The lowest three permission bits in words. For folders they mean
/// something else than for files.
pub fn permission_words(bits: u32, folder: bool) -> String {
    let words = if folder {
        ["list", "add and remove", "open"]
    } else {
        ["read", "write", "run"]
    };
    let allowed: Vec<&str> = [4, 2, 1]
        .into_iter()
        .zip(words)
        .filter_map(|(bit, word)| (bits & bit != 0).then_some(word))
        .collect();
    if allowed.is_empty() {
        "no access".to_owned()
    } else {
        allowed.join(", ")
    }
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

/// Title and detail for a running transfer, e.g. `("Copy: 64%",
/// "812.4 MiB of 1.3 GiB — main.rs")`. While the total is unknown the
/// title has no percentage and the detail says the job is preparing.
pub fn progress_text(verb: &str, progress: &Progress) -> (String, String) {
    let current = progress
        .current
        .as_deref()
        .and_then(|path| path.file_name())
        .map(|name| format!(" — {}", name.to_string_lossy()))
        .unwrap_or_default();
    match (progress.total, progress.fraction()) {
        (Some(total), Some(fraction)) => (
            format!("{verb}: {}%", (fraction * 100.0).floor() as u32),
            format!(
                "{} of {}{current}",
                format_size(progress.done),
                format_size(total)
            ),
        ),
        _ => (verb.to_owned(), format!("Preparing{current}")),
    }
}

/// One-line result of a finished search, e.g.
/// `12 found in 340 folders · 2 could not be read`.
pub fn search_status(summary: &SearchSummary) -> String {
    let found = match summary.matches {
        1 => "1 match".to_owned(),
        n => format!("{n} matches"),
    };
    let folders = match summary.folders_searched {
        1 => "1 folder".to_owned(),
        n => format!("{n} folders"),
    };
    let mut text = if summary.cancelled {
        format!("Stopped: {found} so far")
    } else {
        format!("{found} in {folders}")
    };
    if summary.truncated {
        text.push_str(&format!(" · showing the first {MAX_RESULTS}"));
    }
    if summary.error_count > 0 {
        text.push_str(&format!(" · {} could not be read", summary.error_count));
    }
    text
}

/// Message for a finished job that did not fully succeed, e.g.
/// `Copied 2 of 3 items. “a.txt”: … already exists`. `None` on success.
/// `done_verb` is the past tense shown to the user ("Copied", "Moved").
pub fn job_problem_summary(done_verb: &str, report: &JobReport) -> Option<String> {
    if report.is_success() {
        return None;
    }
    let total = report.outcomes.len();
    let done = report.done_paths().count();
    let items = if total == 1 { "item" } else { "items" };
    let mut message = format!("{done_verb} {done} of {total} {items}.");
    if report.cancelled {
        message.push_str(" Cancelled.");
    }

    let failures: Vec<String> = report
        .outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::Failed { path, error } => Some(format!(
                "“{}”: {error}",
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
            )),
            _ => None,
        })
        .collect();
    if let Some(first) = failures.first() {
        message.push(' ');
        message.push_str(first);
        if failures.len() > 1 {
            message.push_str(&format!(" (and {} more errors)", failures.len() - 1));
        }
    }
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::{
        format_size, job_problem_summary, permission_words, permissions, progress_text,
        search_status, selection_summary,
    };
    use crate::fs::FsError;
    use crate::operations::{JobReport, Outcome, Progress};
    use crate::search::SearchSummary;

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

    #[test]
    fn job_summary_is_silent_on_success() {
        let report = JobReport {
            outcomes: vec![Outcome::Done {
                path: "/d/a".into(),
            }],
            cancelled: false,
        };
        assert_eq!(job_problem_summary("Copied", &report), None);
    }

    #[test]
    fn job_summary_counts_and_names_failures() {
        let report = JobReport {
            outcomes: vec![
                Outcome::Done {
                    path: "/d/a".into(),
                },
                Outcome::Failed {
                    path: "/s/b.txt".into(),
                    error: FsError::AlreadyExists {
                        path: "/d/b.txt".into(),
                    },
                },
                Outcome::Failed {
                    path: "/s/c".into(),
                    error: FsError::NotFound {
                        path: "/s/c".into(),
                    },
                },
            ],
            cancelled: false,
        };
        assert_eq!(
            job_problem_summary("Copied", &report).unwrap(),
            "Copied 1 of 3 items. “b.txt”: /d/b.txt already exists (and 1 more errors)"
        );
    }

    #[test]
    fn job_summary_mentions_cancel() {
        let report = JobReport {
            outcomes: vec![
                Outcome::Done {
                    path: "/d/a".into(),
                },
                Outcome::Cancelled {
                    path: "/s/b".into(),
                },
            ],
            cancelled: true,
        };
        assert_eq!(
            job_problem_summary("Moved", &report).unwrap(),
            "Moved 1 of 2 items. Cancelled."
        );
    }

    #[test]
    fn progress_text_with_known_total() {
        let progress = Progress {
            done: 512 * 1024,
            total: Some(1024 * 1024),
            current: Some("/src/main.rs".into()),
        };
        assert_eq!(
            progress_text("Copy", &progress),
            (
                "Copy: 50%".to_owned(),
                "512.0 KiB of 1.0 MiB — main.rs".to_owned()
            )
        );
    }

    #[test]
    fn progress_text_while_preparing() {
        let progress = Progress {
            done: 0,
            total: None,
            current: Some("/src/project".into()),
        };
        assert_eq!(
            progress_text("Move", &progress),
            ("Move".to_owned(), "Preparing — project".to_owned())
        );
    }

    #[test]
    fn search_status_reports_counts_and_problems() {
        let mut summary = SearchSummary {
            matches: 1,
            folders_searched: 1,
            ..SearchSummary::default()
        };
        assert_eq!(search_status(&summary), "1 match in 1 folder");
        summary.matches = 12;
        summary.folders_searched = 340;
        summary.error_count = 2;
        assert_eq!(
            search_status(&summary),
            "12 matches in 340 folders · 2 could not be read"
        );
        summary.error_count = 0;
        summary.truncated = true;
        summary.matches = 10_000;
        assert_eq!(
            search_status(&summary),
            "10000 matches in 340 folders · showing the first 10000"
        );
    }

    #[test]
    fn search_status_when_stopped() {
        let summary = SearchSummary {
            matches: 3,
            cancelled: true,
            ..SearchSummary::default()
        };
        assert_eq!(search_status(&summary), "Stopped: 3 matches so far");
    }

    #[test]
    fn permissions_match_ls() {
        assert_eq!(permissions(0o755), "rwxr-xr-x (755)");
        assert_eq!(permissions(0o640), "rw-r----- (640)");
        assert_eq!(permissions(0o000), "--------- (000)");
        assert_eq!(permissions(0o4755), "rwsr-xr-x (4755)");
        assert_eq!(permissions(0o1777), "rwxrwxrwt (1777)");
        assert_eq!(permissions(0o7644), "rwSr-Sr-T (7644)");
    }

    #[test]
    fn permission_words_depend_on_the_kind() {
        assert_eq!(permission_words(0o6, false), "read, write");
        assert_eq!(permission_words(0o5, true), "list, open");
        assert_eq!(permission_words(0o755 >> 6, false), "read, write, run");
        assert_eq!(permission_words(0, true), "no access");
    }
}
