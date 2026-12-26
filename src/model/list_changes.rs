use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use super::FileEntry;

/// Past this many separate changes, replacing the whole list is cheaper.
const MAX_SPLICES: usize = 64;

/// Replaces `removed` items at `position` with `added` (a range of the new
/// list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Splice {
    pub position: usize,
    pub removed: usize,
    pub added: Range<usize>,
}

/// The splices that turn `old` into `new` when applied in order. Entries
/// that did not change are left alone, so a list view keeps its scroll
/// position and keyboard cursor.
pub fn list_changes(old: &[&FileEntry], new: &[FileEntry]) -> Vec<Splice> {
    let whole = Splice {
        position: 0,
        removed: old.len(),
        added: 0..new.len(),
    };
    let positions: HashMap<&Path, usize> = new
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.path.as_path(), index))
        .collect();

    let mut splices = Vec::new();
    // Ends of the part already matched.
    let (mut old_end, mut new_end) = (0, 0);
    let kept = old.iter().enumerate().filter_map(|(old_index, entry)| {
        let new_index = *positions.get(entry.path.as_path())?;
        (new[new_index] == **entry).then_some((old_index, new_index))
    });
    for (old_index, new_index) in kept.chain([(old.len(), new.len())]) {
        if new_index < new_end {
            // Unchanged entries in another order: the list was re-sorted.
            return vec![whole];
        }
        if old_index > old_end || new_index > new_end {
            splices.push(Splice {
                // Everything before is already as in `new`.
                position: new_end,
                removed: old_index - old_end,
                added: new_end..new_index,
            });
        }
        (old_end, new_end) = (old_index + 1, new_index + 1);
    }
    if splices.len() > MAX_SPLICES {
        return vec![whole];
    }
    splices
}
