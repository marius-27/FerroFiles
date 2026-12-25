//! Recursive search by name, meant to run on a worker thread.
//!
//! The walk is breadth-first, so results near the starting folder come
//! first. Symbolic links can match but are never followed, and each folder
//! is visited at most once (by device and inode), so the walk always ends,
//! even with bind-mount loops. Folders that cannot be read are counted and
//! skipped; they do not stop the search.

use std::collections::{HashSet, VecDeque};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::fs::{FsError, list_dir};
use crate::model::{EntryKind, FileEntry};
use crate::operations::CancelToken;

/// Most results kept; the search stops there to bound memory.
pub const MAX_RESULTS: usize = 10_000;
/// Most errors kept with their details (all are counted).
const MAX_KEPT_ERRORS: usize = 50;
/// Results are handed over at least this often while searching...
const BATCH_INTERVAL: Duration = Duration::from_millis(100);
/// ...or whenever this many are waiting.
const BATCH_SIZE: usize = 200;
/// Kernel pseudo-filesystems: huge, generated on the fly, never what a
/// name search is after. Skipped unless the search starts inside them.
const PSEUDO_FILESYSTEMS: [&str; 2] = ["/proc", "/sys"];

/// Which kinds of entries may match.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KindFilter {
    #[default]
    Any,
    Files,
    Folders,
}

/// A name pattern, matched case-insensitively against the whole name
/// when it contains `*` (any run of characters) or `?` (one character),
/// otherwise anywhere in the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamePattern {
    chars: Vec<char>,
    wildcard: bool,
}

impl NamePattern {
    /// `None` for a blank pattern, which would match everything.
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        Some(Self {
            chars: text.to_lowercase().chars().collect(),
            wildcard: text.contains(['*', '?']),
        })
    }

    pub fn matches(&self, name: &str) -> bool {
        let name: Vec<char> = name.to_lowercase().chars().collect();
        if self.wildcard {
            glob_match(&self.chars, &name)
        } else {
            name.windows(self.chars.len())
                .any(|window| window == self.chars.as_slice())
        }
    }
}

/// Wildcard match of the whole `name`, iterative with a single backtrack
/// point (linear for patterns with one `*`, never exponential).
fn glob_match(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some('?') => {
                p += 1;
                n += 1;
            }
            Some(&c) if c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                // Let the last `*` swallow one more character.
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// What to look for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub pattern: NamePattern,
    pub kind: KindFilter,
    /// Also match hidden entries and look inside hidden folders.
    pub include_hidden: bool,
}

impl SearchQuery {
    fn accepts(&self, entry: &FileEntry) -> bool {
        let kind_ok = match self.kind {
            KindFilter::Any => true,
            KindFilter::Files => !entry.leads_to_dir(),
            KindFilter::Folders => entry.leads_to_dir(),
        };
        kind_ok && self.pattern.matches(&entry.display_name())
    }
}

/// How a search ended.
#[derive(Debug, Default)]
pub struct SearchSummary {
    pub matches: usize,
    pub folders_searched: usize,
    /// Number of folders or entries that could not be read.
    pub error_count: usize,
    /// The first few of those errors.
    pub errors: Vec<FsError>,
    /// Stopped at [`MAX_RESULTS`].
    pub truncated: bool,
    pub cancelled: bool,
}

impl SearchSummary {
    fn record_error(&mut self, error: FsError) {
        self.error_count += 1;
        if self.errors.len() < MAX_KEPT_ERRORS {
            self.errors.push(error);
        }
    }
}

/// Searches below `root` (not `root` itself) and hands matches to
/// `on_batch` in groups as they are found. Checks `cancel` between
/// folders and entries.
pub fn search(
    root: &Path,
    query: &SearchQuery,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<FileEntry>),
) -> SearchSummary {
    let mut summary = SearchSummary::default();
    let mut batch = Vec::new();
    let mut last_batch = Instant::now();
    let mut visited = HashSet::new();
    let skipped: Vec<&Path> = PSEUDO_FILESYSTEMS
        .iter()
        .map(Path::new)
        .filter(|pseudo| !root.starts_with(pseudo))
        .collect();
    let mut pending = VecDeque::from([root.to_path_buf()]);

    'walk: while let Some(dir) = pending.pop_front() {
        if cancel.is_cancelled() {
            summary.cancelled = true;
            break;
        }
        if !first_visit(&dir, &mut visited, &mut summary) {
            continue;
        }
        let listing = match list_dir(&dir) {
            Ok(listing) => listing,
            Err(error) => {
                summary.record_error(error);
                continue;
            }
        };
        summary.folders_searched += 1;
        for error in listing.errors {
            summary.record_error(error);
        }

        let mut subfolders: Vec<PathBuf> = Vec::new();
        for entry in listing.entries {
            if entry.hidden && !query.include_hidden {
                continue;
            }
            // Only real folders are entered: links are never followed.
            if entry.kind == EntryKind::Directory && !skipped.contains(&entry.path.as_path()) {
                subfolders.push(entry.path.clone());
            }
            if query.accepts(&entry) {
                batch.push(entry);
                summary.matches += 1;
                if summary.matches >= MAX_RESULTS {
                    summary.truncated = true;
                    break 'walk;
                }
            }
            if batch.len() >= BATCH_SIZE || last_batch.elapsed() >= BATCH_INTERVAL {
                if !batch.is_empty() {
                    on_batch(std::mem::take(&mut batch));
                }
                last_batch = Instant::now();
                if cancel.is_cancelled() {
                    summary.cancelled = true;
                    break 'walk;
                }
            }
        }
        // Stable order between runs: subfolders by name.
        subfolders.sort();
        pending.extend(subfolders);
    }

    if !batch.is_empty() {
        on_batch(batch);
    }
    summary
}

/// Remembers `dir` by device and inode; false if it was already searched
/// (a bind mount can show the same folder twice) or cannot be read.
fn first_visit(dir: &Path, visited: &mut HashSet<(u64, u64)>, summary: &mut SearchSummary) -> bool {
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) => visited.insert((metadata.dev(), metadata.ino())),
        Err(error) => {
            summary.record_error(FsError::from_io(dir, error));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NamePattern;

    fn matches(pattern: &str, name: &str) -> bool {
        NamePattern::new(pattern).unwrap().matches(name)
    }

    #[test]
    fn blank_patterns_are_refused() {
        assert_eq!(NamePattern::new("   "), None);
    }

    #[test]
    fn plain_text_matches_anywhere_ignoring_case() {
        assert!(matches("port", "Report.PDF"));
        assert!(matches("ȘCOALĂ", "școală 2026"));
        assert!(!matches("reports", "report"));
    }

    #[test]
    fn wildcards_match_the_whole_name() {
        assert!(matches("*.rs", "main.rs"));
        assert!(!matches("*.rs", "main.rs.bak"));
        assert!(matches("ma?n.*", "MAIN.rs"));
        assert!(matches("*a*b*c*", "xxaxxbxxcxx"));
        assert!(!matches("*a*b*c*", "xxaxxcxxbxx"));
        assert!(matches("*", "anything"));
        assert!(!matches("?", ""));
    }

    #[test]
    fn wildcard_matching_stays_fast_on_hard_cases() {
        let name = "a".repeat(5_000);
        let pattern = format!("{}b", "*a".repeat(30));
        let start = std::time::Instant::now();
        assert!(!matches(&pattern, &name));
        assert!(start.elapsed().as_secs() < 2);
    }
}
