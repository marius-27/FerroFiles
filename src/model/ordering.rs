//! Ordering of directory entries. Rules:
//! - folders (and links to folders) always come before files, in both directions;
//! - entries without a value for the sort key (unknown size or date) come
//!   after those with one, in both directions;
//! - ties are broken by name, so the order is always deterministic.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::FileEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Modified,
    /// By file extension, which groups files of the same type.
    Type,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

impl SortDirection {
    fn apply(self, ordering: Ordering) -> Ordering {
        match self {
            Self::Ascending => ordering,
            Self::Descending => ordering.reverse(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SortOrder {
    pub key: SortKey,
    pub direction: SortDirection,
}

impl SortOrder {
    pub fn new(key: SortKey, direction: SortDirection) -> Self {
        Self { key, direction }
    }
}

/// How a tab shows its folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewOptions {
    pub show_hidden: bool,
    pub sort: SortOrder,
}

/// Sorts `entries` in place. The sort is stable and total.
pub fn sort_entries(entries: &mut [FileEntry], order: SortOrder) {
    entries.sort_by(|a, b| compare_entries(a, b, order));
}

/// The entries a pane shows: hidden ones dropped unless `show_hidden`,
/// then sorted. Filtering never touches the filesystem.
pub fn visible_entries(
    entries: &[FileEntry],
    show_hidden: bool,
    order: SortOrder,
) -> Vec<FileEntry> {
    let mut visible: Vec<FileEntry> = entries
        .iter()
        .filter(|entry| show_hidden || !entry.hidden)
        .cloned()
        .collect();
    sort_entries(&mut visible, order);
    visible
}

/// Positions in `entries` of the paths in `selected`. Used to restore a
/// selection after the list is rebuilt: matching by path, never by index,
/// keeps a re-sort from moving the selection onto other files. Paths that
/// are gone (deleted, or now hidden) are simply not selected.
pub fn positions_of(selected: &HashSet<PathBuf>, entries: &[FileEntry]) -> Vec<u32> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| selected.contains(&entry.path))
        .filter_map(|(index, _)| u32::try_from(index).ok())
        .collect()
}

pub fn compare_entries(a: &FileEntry, b: &FileEntry, order: SortOrder) -> Ordering {
    let direction = order.direction;
    let folders_first = b.leads_to_dir().cmp(&a.leads_to_dir());

    let by_key = match order.key {
        SortKey::Name => Ordering::Equal,
        SortKey::Size => compare_known_first(a.size, b.size, direction),
        SortKey::Modified => compare_known_first(a.modified, b.modified, direction),
        SortKey::Type => direction.apply(extension(&a.path).cmp(&extension(&b.path))),
    };

    // Names follow the chosen direction only when sorting by name;
    // otherwise ties read A→Z.
    let name_direction = if order.key == SortKey::Name {
        direction
    } else {
        SortDirection::Ascending
    };

    folders_first
        .then(by_key)
        .then_with(|| name_direction.apply(compare_names(a, b)))
}

/// Known values in the requested direction; unknown values always last.
fn compare_known_first<T: Ord>(a: Option<T>, b: Option<T>, direction: SortDirection) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => direction.apply(a.cmp(&b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Lowercase extension; files without one sort first.
fn extension(path: &Path) -> Option<String> {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
}

/// Case-insensitive natural order ("file2" before "file10"), then the raw
/// bytes so that names differing only in case or encoding never tie.
fn compare_names(a: &FileEntry, b: &FileEntry) -> Ordering {
    natural_cmp(
        &a.display_name().to_lowercase(),
        &b.display_name().to_lowercase(),
    )
    .then_with(|| a.name.as_encoded_bytes().cmp(b.name.as_encoded_bytes()))
}

/// Compares strings treating runs of ASCII digits as numbers.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a = a.chars().peekable();
    let mut b = b.chars().peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let left = take_digits(&mut a);
                let right = take_digits(&mut b);
                let ordering = compare_numbers(&left, &right);
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(&y);
                }
                a.next();
                b.next();
            }
        }
    }
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut digits = String::new();
    while let Some(c) = chars.peek().copied().filter(char::is_ascii_digit) {
        digits.push(c);
        chars.next();
    }
    digits
}

/// Compares digit strings by numeric value without overflow; with equal
/// values, fewer leading zeros first ("7" before "007").
fn compare_numbers(a: &str, b: &str) -> Ordering {
    let a_trimmed = a.trim_start_matches('0');
    let b_trimmed = b.trim_start_matches('0');
    a_trimmed
        .len()
        .cmp(&b_trimmed.len())
        .then_with(|| a_trimmed.cmp(b_trimmed))
        .then_with(|| a.len().cmp(&b.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_compares_numbers_by_value() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("file10", "file9"), Ordering::Greater);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("7", "007"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "abc"), Ordering::Equal);
        let huge = "99999999999999999999999999";
        assert_eq!(natural_cmp(huge, "1"), Ordering::Greater);
    }
}
