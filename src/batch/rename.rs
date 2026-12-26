//! Planning the renaming of several entries of one folder. Nothing here
//! touches the disk: the plan is shown to the user before it is applied.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use crate::fs::{NameProblem, validate_name};

/// How new names are made. Names are handled as bytes, so parts that are not
/// valid UTF-8 stay exactly as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameRule {
    /// Replaces every occurrence of `find`, which is case-sensitive.
    Replace {
        find: String,
        with: String,
        /// Also look in the extension.
        extension: bool,
    },
    /// Builds the name from a template: `{name}` is the old name without its
    /// extension, `{n}` a number counting up from `start`, padded with zeros
    /// to the same length. The extension is kept.
    Template { template: String, start: u64 },
}

/// An entry to rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchItem {
    pub name: OsString,
    /// Folders have no extension: "photos.2024" is one name.
    pub folder: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameProblem {
    Invalid(NameProblem),
    /// Another entry of the plan would get the same name.
    Duplicate,
    /// An entry that keeps its name already has this one.
    Taken,
}

impl fmt::Display for RenameProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(problem) => problem.fmt(f),
            Self::Duplicate => f.write_str("several items would get this name"),
            Self::Taken => f.write_str("the name is already used in this folder"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub from: OsString,
    pub to: OsString,
    pub problem: Option<RenameProblem>,
}

impl Planned {
    pub fn changes(&self) -> bool {
        self.from != self.to
    }
}

/// What would happen to each entry, in the given order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchPlan {
    pub items: Vec<Planned>,
}

impl BatchPlan {
    pub fn problems(&self) -> usize {
        let has_problem = |item: &&Planned| item.problem.is_some();
        self.items.iter().filter(has_problem).count()
    }

    pub fn changes(&self) -> usize {
        self.items.iter().filter(|item| item.changes()).count()
    }

    /// The renames to do, or `None` while there is nothing to do or anything
    /// is wrong: a plan is applied as shown or not at all.
    pub fn renames(&self) -> Option<Vec<(OsString, OsString)>> {
        if self.problems() > 0 || self.changes() == 0 {
            return None;
        }
        Some(
            self.items
                .iter()
                .filter(|item| item.changes())
                .map(|item| (item.from.clone(), item.to.clone()))
                .collect(),
        )
    }
}

/// Plans new names for `items`. `folder` holds every name in their folder,
/// hidden ones and the items themselves included.
pub fn plan_renames(
    items: &[BatchItem],
    rule: &RenameRule,
    folder: &HashSet<OsString>,
) -> BatchPlan {
    let last = match rule {
        RenameRule::Template { start, .. } => {
            start.saturating_add((items.len() as u64).saturating_sub(1))
        }
        RenameRule::Replace { .. } => 0,
    };
    let digits = last.to_string().len();
    let names: Vec<OsString> = (0u64..)
        .zip(items)
        .map(|(index, item)| new_name(item, rule, index, digits))
        .collect();

    let mut wanted: HashMap<&OsStr, usize> = HashMap::new();
    for name in &names {
        *wanted.entry(name).or_default() += 1;
    }
    // Names that become free because their entry is renamed.
    let leaving: HashSet<&OsStr> = items
        .iter()
        .zip(&names)
        .filter(|(item, name)| item.name != **name)
        .map(|(item, _)| item.name.as_os_str())
        .collect();

    let planned = items.iter().zip(&names).map(|(item, name)| {
        let problem = if item.name == *name {
            // Reported on the entry that wants this name, not on the one
            // that keeps it.
            None
        } else if let Err(problem) = validate_name(name) {
            Some(RenameProblem::Invalid(problem))
        } else if folder.contains(name) && !leaving.contains(name.as_os_str()) {
            Some(RenameProblem::Taken)
        } else if wanted[name.as_os_str()] > 1 {
            Some(RenameProblem::Duplicate)
        } else {
            None
        };
        Planned {
            from: item.name.clone(),
            to: name.clone(),
            problem,
        }
    });
    BatchPlan {
        items: planned.collect(),
    }
}

fn new_name(item: &BatchItem, rule: &RenameRule, index: u64, digits: usize) -> OsString {
    let whole = item.name.as_bytes();
    let (stem, extension) = if item.folder {
        (whole, &b""[..])
    } else {
        split_extension(&item.name)
    };
    let bytes = match rule {
        RenameRule::Replace {
            find,
            with,
            extension: true,
        } => replace(whole, find.as_bytes(), with.as_bytes()),
        RenameRule::Replace { find, with, .. } => {
            let mut name = replace(stem, find.as_bytes(), with.as_bytes());
            name.extend_from_slice(extension);
            name
        }
        RenameRule::Template { template, start } => {
            let number = format!("{:0digits$}", start.saturating_add(index));
            let mut name = fill(template, stem, &number);
            // An empty name must be seen as such, not as ".txt".
            if !name.is_empty() {
                name.extend_from_slice(extension);
            }
            name
        }
    };
    OsString::from_vec(bytes)
}

/// "photo.jpg" as "photo" and ".jpg"; ".bashrc" has no extension.
fn split_extension(name: &OsStr) -> (&[u8], &[u8]) {
    let bytes = name.as_bytes();
    let length = Path::new(name)
        .extension()
        .map_or(0, |extension| extension.len() + 1);
    bytes.split_at(bytes.len() - length)
}

fn replace(text: &[u8], find: &[u8], with: &[u8]) -> Vec<u8> {
    if find.is_empty() {
        return text.to_vec();
    }
    let mut result = Vec::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix(find) {
            result.extend_from_slice(with);
            rest = after;
        } else {
            result.push(rest[0]);
            rest = &rest[1..];
        }
    }
    result
}

/// Fills in the placeholders in one pass, so that a file whose own name
/// contains "{n}" is not changed twice.
fn fill(template: &str, name: &[u8], number: &str) -> Vec<u8> {
    let mut result = Vec::new();
    let mut rest = template;
    while let Some(next) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("{name}") {
            result.extend_from_slice(name);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{n}") {
            result.extend_from_slice(number.as_bytes());
            rest = after;
        } else {
            let (start, after) = rest.split_at(next.len_utf8());
            result.extend_from_slice(start.as_bytes());
            rest = after;
        }
    }
    result
}
