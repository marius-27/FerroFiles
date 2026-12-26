//! File operations started from the UI: dialogs, background job, refresh.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ferrofiles::format::job_problem_summary;
use ferrofiles::model::FileEntry;
use ferrofiles::operations::{Job, JobReport};
use gtk::gio;
use gtk::prelude::*;

use super::name_dialog::{NameRequest, ask_name};
use super::window::Panes;
use super::{batch_rename, jobs};

fn parent_window(panes: &Panes) -> Option<gtk::Window> {
    panes.active_pane().widget().root().and_downcast()
}

/// Asks for a name and creates a folder in the active pane's folder.
pub fn new_folder(panes: &Rc<Panes>) {
    let Some(parent) = panes.active_pane().dir() else {
        return;
    };
    let request = NameRequest {
        title: "New folder",
        accept_label: "Create",
        initial: "New folder",
        select_stem: false,
    };
    let weak = Rc::downgrade(panes);
    ask_name(parent_window(panes).as_ref(), request, move |name| {
        let Some(panes) = weak.upgrade() else { return };
        let job = Job::CreateFolder {
            parent: parent.clone(),
            name,
        };
        let folder = parent.clone();
        run_job(&panes, job, None, move |panes, origin, report| {
            finish_single(panes, origin, &folder, &report, "Cannot create folder");
        });
    });
}

/// Asks for a new name for the selected entry of the active pane, or for a
/// rule and a confirmed preview if several are selected.
pub fn rename(panes: &Rc<Panes>) {
    let entries = panes.active_pane().selected_entries();
    if entries.len() > 1 {
        return rename_several(panes, &entries);
    }
    let [entry] = entries.as_slice() else {
        return;
    };
    let Some(parent) = entry.path.parent().map(Path::to_path_buf) else {
        return;
    };

    let shown_name = entry.display_name().into_owned();
    let original_name = entry.name.clone();
    let path = entry.path.clone();
    let request = NameRequest {
        title: "Rename",
        accept_label: "Rename",
        initial: &shown_name,
        select_stem: !entry.leads_to_dir(),
    };
    let weak = Rc::downgrade(panes);
    let shown = shown_name.clone();
    ask_name(parent_window(panes).as_ref(), request, move |new_name| {
        // A non-UTF-8 name is shown lossily; if the text was left as shown,
        // the user did not ask to change the real bytes.
        let unchanged_lossy = original_name.to_str().is_none() && new_name == *shown;
        if new_name == original_name || unchanged_lossy {
            return;
        }
        let Some(panes) = weak.upgrade() else { return };
        let job = Job::Rename {
            path: path.clone(),
            new_name,
        };
        let folder = parent.clone();
        run_job(&panes, job, None, move |panes, origin, report| {
            finish_single(panes, origin, &folder, &report, "Cannot rename");
        });
    });
}

fn rename_several(panes: &Rc<Panes>, entries: &[FileEntry]) {
    let Some(folder) = panes.active_pane().dir() else {
        return;
    };
    let weak = Rc::downgrade(panes);
    let window = parent_window(panes);
    batch_rename::ask(window.as_ref(), folder.clone(), entries, move |renames| {
        let Some(panes) = weak.upgrade() else { return };
        let job = Job::BatchRename {
            folder: folder.clone(),
            renames,
        };
        let folder = folder.clone();
        run_job(&panes, job, None, move |panes, origin, report| {
            reload_folder(panes, origin, &folder, &report);
            if let Some(message) = job_problem_summary("Renamed", &report) {
                panes.sides[origin].current().show_message(&message, true);
            }
        });
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Copy,
    Move,
}

impl Transfer {
    fn verb(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
        }
    }

    fn done_verb(self) -> &'static str {
        match self {
            Self::Copy => "Copied",
            Self::Move => "Moved",
        }
    }
}

/// Copies or moves the active pane's selection into the other pane's
/// folder, after a confirmation naming source, destination and items.
pub fn copy_or_move(panes: &Rc<Panes>, kind: Transfer) {
    let origin = panes.active.get();
    let source_pane = panes.sides[origin].current();
    let target_pane = panes.sides[1 - origin].current();
    let (Some(source_dir), Some(destination)) = (source_pane.dir(), target_pane.dir()) else {
        return;
    };
    let entries = source_pane.selected_entries();
    if entries.is_empty() {
        return;
    }

    let count = entries.len();
    let detail = format!(
        "From: {}\nTo: {}\n\n{}",
        source_dir.display(),
        destination.display(),
        name_list(&entries)
    );
    let message = format!("{} {count} {}?", kind.verb(), items(count));

    let sources: Vec<PathBuf> = entries.into_iter().map(|entry| entry.path).collect();
    confirm(panes, &message, &detail, kind.verb(), move |panes| {
        let job = match kind {
            Transfer::Copy => Job::Copy {
                sources,
                destination: destination.clone(),
            },
            Transfer::Move => Job::Move {
                sources,
                destination: destination.clone(),
            },
        };
        run_job(
            panes,
            job,
            Some(kind.verb()),
            move |panes, origin, report| {
                // Both folders may have changed (a failed move can leave
                // partial results); reload every tab showing them, selecting what arrived.
                let arrived: HashSet<PathBuf> =
                    report.done_paths().map(Path::to_path_buf).collect();
                for pane in panes.all_panes() {
                    if pane.dir().as_deref() == Some(destination.as_path()) {
                        pane.reload_selecting(arrived.clone());
                    } else if pane.dir().as_deref() == Some(source_dir.as_path()) {
                        pane.reload();
                    }
                }
                if let Some(message) = job_problem_summary(kind.done_verb(), &report) {
                    panes.sides[origin].current().show_message(&message, true);
                }
            },
        );
    });
}

/// Moves the active pane's selection to the trash after a confirmation
/// that lists the items and says they can be restored. There is no
/// permanent delete.
pub fn trash(panes: &Rc<Panes>) {
    let pane = panes.active_pane();
    let Some(folder) = pane.dir() else { return };
    let entries = pane.selected_entries();
    if entries.is_empty() {
        return;
    }

    let count = entries.len();
    let message = format!("Move {count} {} to the trash?", items(count));
    let detail = format!(
        "From: {}\n\n{}\n\nYou can restore them from the trash.",
        folder.display(),
        name_list(&entries)
    );
    let paths: Vec<PathBuf> = entries.into_iter().map(|entry| entry.path).collect();
    confirm(panes, &message, &detail, "Move to Trash", move |panes| {
        let job = Job::Trash { paths };
        run_job(panes, job, None, move |panes, origin, report| {
            for pane in panes.all_panes() {
                if pane.dir().as_deref() == Some(folder.as_path()) {
                    pane.reload();
                }
            }
            let message = job_problem_summary("Trashed", &report).unwrap_or_else(|| {
                let done = report.done_paths().count();
                format!("Moved {done} {} to the trash.", items(done))
            });
            panes.sides[origin]
                .current()
                .show_message(&message, !report.is_success());
        });
    });
}

fn items(count: usize) -> &'static str {
    if count == 1 { "item" } else { "items" }
}

/// Up to five names as a bulleted list, then how many more.
fn name_list(entries: &[FileEntry]) -> String {
    let mut names: Vec<String> = entries
        .iter()
        .take(5)
        .map(|entry| format!("• {}", entry.display_name()))
        .collect();
    if entries.len() > 5 {
        names.push(format!("… and {} more", entries.len() - 5));
    }
    names.join("\n")
}

/// Modal question with Cancel and `accept`; runs `on_accept` only when
/// `accept` is chosen (Esc and closing the dialog cancel).
fn confirm(
    panes: &Rc<Panes>,
    message: &str,
    detail: &str,
    accept: &str,
    on_accept: impl FnOnce(&Rc<Panes>) + 'static,
) {
    let dialog = gtk::AlertDialog::builder()
        .modal(true)
        .message(message)
        .detail(detail)
        .buttons(["Cancel", accept])
        .cancel_button(0)
        .default_button(1)
        .build();
    let weak = Rc::downgrade(panes);
    dialog.choose(
        parent_window(panes).as_ref(),
        None::<&gio::Cancellable>,
        move |choice| {
            if choice == Ok(1)
                && let Some(panes) = weak.upgrade()
            {
                on_accept(&panes);
            }
        },
    );
}

/// After creating or renaming one entry: reload every tab showing
/// `folder` and select the result on the side that started it.
fn finish_single(panes: &Panes, origin: usize, folder: &Path, report: &JobReport, failure: &str) {
    if let Some(error) = report.errors().next() {
        panes.sides[origin]
            .current()
            .show_message(&format!("{failure}: {error}"), true);
        return;
    }
    reload_folder(panes, origin, folder, report);
}

/// Reloads every tab showing `folder`; those on the side that started the
/// job select what it produced.
fn reload_folder(panes: &Panes, origin: usize, folder: &Path, report: &JobReport) {
    let result: HashSet<PathBuf> = report.done_paths().map(Path::to_path_buf).collect();
    for (index, side) in panes.sides.iter().enumerate() {
        for pane in side.panes() {
            if pane.dir().as_deref() != Some(folder) {
                continue;
            }
            if index == origin {
                pane.reload_selecting(result.clone());
            } else {
                pane.reload();
            }
        }
    }
}

/// Runs `job` in the background with actions disabled. With a `verb`
/// ("Copy"), the progress panel shows progress and offers Cancel. `after`
/// gets the panes, the index of the side that started the job, and the
/// report.
fn run_job(
    panes: &Rc<Panes>,
    job: Job,
    verb: Option<&'static str>,
    after: impl FnOnce(&Panes, usize, JobReport) + 'static,
) {
    let origin = panes.active.get();
    panes.set_busy(true);
    if let Some(verb) = verb {
        panes.progress.start(verb);
    }

    let weak_progress = Rc::downgrade(panes);
    let weak = Rc::downgrade(panes);
    let started = jobs::run(
        job,
        move |progress| {
            if let (Some(verb), Some(panes)) = (verb, weak_progress.upgrade()) {
                panes.progress.update(verb, &progress);
            }
        },
        move |report| {
            let Some(panes) = weak.upgrade() else { return };
            panes.job.borrow_mut().take();
            panes.progress.finish();
            panes.set_busy(false);
            after(&panes, origin, report);
        },
    );

    match started {
        Ok(handle) => *panes.job.borrow_mut() = Some(handle),
        Err(error) => {
            panes.progress.finish();
            panes.set_busy(false);
            panes.sides[origin]
                .current()
                .show_message(&format!("Could not start the operation: {error}"), true);
        }
    }
}
