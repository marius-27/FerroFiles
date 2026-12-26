//! Batch renaming: the plan, its problems, and applying it safely.
//! Everything runs inside temporary directories.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use ferrofiles::batch::{BatchItem, BatchPlan, RenameProblem, RenameRule, plan_renames};
use ferrofiles::fs::{FsError, NameProblem};
use ferrofiles::operations::{CancelToken, Job, JobReport, execute};
use tempfile::TempDir;

fn replace(find: &str, with: &str) -> RenameRule {
    RenameRule::Replace {
        find: find.into(),
        with: with.into(),
        extension: false,
    }
}

fn template(template: &str, start: u64) -> RenameRule {
    RenameRule::Template {
        template: template.into(),
        start,
    }
}

/// Plans for files called `names`, in a folder that also holds `others`.
fn plan(names: &[&str], others: &[&str], rule: &RenameRule) -> BatchPlan {
    let items: Vec<BatchItem> = names
        .iter()
        .map(|name| BatchItem {
            name: name.into(),
            folder: false,
        })
        .collect();
    let folder = names.iter().chain(others).map(OsString::from).collect();
    plan_renames(&items, rule, &folder)
}

fn new_names(plan: &BatchPlan) -> Vec<&str> {
    plan.items.iter().map(|i| i.to.to_str().unwrap()).collect()
}

fn problems(plan: &BatchPlan) -> Vec<Option<RenameProblem>> {
    plan.items.iter().map(|item| item.problem).collect()
}

#[test]
fn replaces_text_but_not_in_the_extension() {
    let names = ["txt a.txt", "a a.tar.gz", "none"];
    let result = plan(&names, &[], &replace("a", "b"));
    assert_eq!(new_names(&result), ["txt b.txt", "b b.tbr.gz", "none"]);
    let result = plan(&["txt.txt"], &[], &replace("txt", "md"));
    assert_eq!(new_names(&result), ["md.txt"]);

    let everywhere = RenameRule::Replace {
        find: "txt".into(),
        with: "md".into(),
        extension: true,
    };
    assert_eq!(new_names(&plan(&["a.txt"], &[], &everywhere)), ["a.md"]);
}

#[test]
fn an_empty_search_changes_nothing() {
    let result = plan(&["a", "b"], &[], &replace("", "x"));
    assert_eq!(result.changes(), 0);
    assert_eq!(result.renames(), None);
}

#[test]
fn templates_number_in_order_and_pad() {
    let names = ["c.jpg", "a.jpg", ".hidden"];
    let result = plan(&names, &[], &template("{n} {name}", 8));
    assert_eq!(new_names(&result), ["08 c.jpg", "09 a.jpg", "10 .hidden"]);
    // Placeholders inside the old name are plain text.
    let result = plan(&["{n}.txt"], &[], &template("{name}-{n}{x}", 1));
    assert_eq!(new_names(&result), ["{n}-1{x}.txt"]);
}

#[test]
fn folders_have_no_extension() {
    let item = BatchItem {
        name: "trip.2024".into(),
        folder: true,
    };
    let all = HashSet::from([item.name.clone()]);
    let result = plan_renames(std::slice::from_ref(&item), &replace("2024", "2025"), &all);
    assert_eq!(new_names(&result), ["trip.2025"]);
}

#[test]
fn bytes_that_are_not_utf8_are_kept() {
    let item = BatchItem {
        name: OsStr::from_bytes(b"caf\xe9 old.txt").into(),
        folder: false,
    };
    let result = plan_renames(&[item], &replace("old", "new"), &HashSet::new());
    assert_eq!(result.items[0].to.as_bytes(), b"caf\xe9 new.txt");
}

#[test]
fn collisions_and_invalid_names_block_the_whole_plan() {
    let taken = Some(RenameProblem::Taken);
    let duplicate = Some(RenameProblem::Duplicate);

    let result = plan(&["a1", "a2"], &["b1"], &replace("a", "b"));
    assert_eq!(problems(&result), [taken, None]);
    assert_eq!(result.renames(), None);

    let result = plan(&["a", "b"], &[], &template("same", 1));
    assert_eq!(problems(&result), [duplicate, duplicate]);

    // "b" is selected too, but keeps its name.
    let result = plan(&["a", "b"], &[], &replace("a", "b"));
    assert_eq!(problems(&result), [taken, None]);

    let invalid = |problem| Some(RenameProblem::Invalid(problem));
    let result = plan(&["a"], &[], &replace("a", "x/y"));
    assert_eq!(problems(&result), [invalid(NameProblem::ContainsSlash)]);
    let result = plan(&["a.txt"], &[], &template("", 1));
    assert_eq!(problems(&result), [invalid(NameProblem::Empty)]);
    let result = plan(&["a"], &[], &template(&"x".repeat(256), 1));
    assert_eq!(problems(&result), [invalid(NameProblem::TooLong)]);
}

#[test]
fn a_name_that_becomes_free_is_not_a_collision() {
    let result = plan(&["1", "2", "3"], &[], &template("{n}", 2));
    assert_eq!(new_names(&result), ["2", "3", "4"]);
    assert_eq!(result.problems(), 0);
    assert_eq!(result.renames().unwrap().len(), 3);
}

/// A folder of files whose content is their original name.
fn files(names: &[&str]) -> TempDir {
    let tmp = TempDir::new().unwrap();
    for name in names {
        fs::write(tmp.path().join(name), name).unwrap();
    }
    tmp
}

/// Every file as "name=content", sorted.
fn state(dir: &Path) -> Vec<String> {
    let mut state: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let content = fs::read_to_string(entry.path()).unwrap();
            format!("{}={content}", entry.file_name().to_string_lossy())
        })
        .collect();
    state.sort();
    state
}

fn apply(dir: &Path, renames: &[(&str, &str)], cancel: &CancelToken) -> JobReport {
    let job = Job::BatchRename {
        folder: dir.to_path_buf(),
        renames: renames.iter().map(|(a, b)| (a.into(), b.into())).collect(),
    };
    execute(&job, cancel, &mut |_| {})
}

#[test]
fn chains_and_cycles_are_renamed_correctly() {
    let tmp = files(&["1", "2", "3", "a", "b", "c", "x", "y", "other"]);
    let renames = [
        ("1", "2"),
        ("2", "3"),
        ("3", "4"),
        ("a", "b"),
        ("b", "c"),
        ("c", "a"),
        ("x", "y"),
        ("y", "x"),
    ];
    let report = apply(tmp.path(), &renames, &CancelToken::new());
    assert!(report.is_success(), "{report:?}");
    assert_eq!(report.outcomes.len(), renames.len());
    let expected = [
        "2=1",
        "3=2",
        "4=3",
        "a=c",
        "b=a",
        "c=b",
        "other=other",
        "x=y",
        "y=x",
    ];
    assert_eq!(state(tmp.path()), expected);
}

#[test]
fn a_name_taken_after_planning_is_not_replaced() {
    let tmp = files(&["1", "2", "3", "free"]);
    // "3" appeared after the plan 1→2, 2→3 was made.
    let renames = [("1", "2"), ("2", "3"), ("free", "done")];
    let report = apply(tmp.path(), &renames, &CancelToken::new());
    assert_eq!(state(tmp.path()), ["1=1", "2=2", "3=3", "done=free"]);
    assert_eq!(report.done_paths().count(), 1);
    let errors: Vec<_> = report.errors().collect();
    assert!(matches!(
        errors[..],
        [FsError::AlreadyExists { .. }, FsError::AlreadyExists { .. }]
    ));
}

#[test]
fn a_broken_cycle_loses_nothing() {
    // One entry of the cycle is gone: the others still get their names.
    let tmp = files(&["a", "b"]);
    let renames = [("a", "b"), ("b", "c"), ("c", "a")];
    let report = apply(tmp.path(), &renames, &CancelToken::new());
    assert_eq!(report.outcomes.len(), 3);
    assert_eq!(report.errors().count(), 1);
    let left = state(tmp.path());
    assert_eq!(left, ["b=a", "c=b"], "no temporary name is left");
}

#[test]
fn cancelling_leaves_the_rest_untouched() {
    let tmp = files(&["a", "b", "c", "d"]);
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let job = Job::BatchRename {
        folder: tmp.path().to_path_buf(),
        renames: vec![
            ("a".into(), "b".into()),
            ("b".into(), "a".into()),
            ("c".into(), "e".into()),
        ],
    };
    // Cancel while the first group is being renamed.
    let report = execute(&job, &cancel, &mut |_| stop.cancel());
    assert!(report.cancelled);
    assert_eq!(report.outcomes.len(), 3);
    assert_eq!(report.done_paths().count(), 1);
    assert_eq!(state(tmp.path()), ["a=a", "b=b", "d=d", "e=c"]);
}
