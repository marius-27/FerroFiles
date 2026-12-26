//! How a [`FileEntry`] is shown in the file list: icon, type and date.

use std::time::{SystemTime, UNIX_EPOCH};

use ferrofiles::format::format_size;
use ferrofiles::model::{EntryKind, FileEntry, LinkTarget};
use gtk::{gio, glib};

const DIRECTORY_TYPE: &str = "inode/directory";

/// Content type guessed from the name only (no file reads).
fn content_type(entry: &FileEntry) -> glib::GString {
    gio::content_type_guess(Some(&entry.path), None).0
}

pub fn icon(entry: &FileEntry) -> gio::Icon {
    match entry.kind {
        EntryKind::Directory | EntryKind::Symlink(LinkTarget::Directory) => {
            gio::content_type_get_icon(DIRECTORY_TYPE)
        }
        EntryKind::Symlink(LinkTarget::Broken) => gio::ThemedIcon::new("emblem-unreadable").into(),
        EntryKind::Other | EntryKind::Symlink(LinkTarget::Other) => {
            gio::ThemedIcon::new("text-x-generic").into()
        }
        EntryKind::File | EntryKind::Symlink(LinkTarget::File) => {
            gio::content_type_get_icon(&content_type(entry))
        }
    }
}

pub fn type_label(entry: &FileEntry) -> String {
    match entry.kind {
        EntryKind::Directory => "Folder".into(),
        EntryKind::Symlink(LinkTarget::Directory) => "Link to folder".into(),
        EntryKind::Symlink(LinkTarget::Broken) => "Broken link".into(),
        EntryKind::Other | EntryKind::Symlink(LinkTarget::Other) => "Special file".into(),
        EntryKind::File => capitalize(&gio::content_type_get_description(&content_type(entry))),
        EntryKind::Symlink(LinkTarget::File) => format!(
            "Link to {}",
            gio::content_type_get_description(&content_type(entry))
        ),
    }
}

pub fn size_label(entry: &FileEntry) -> String {
    entry.size.map(format_size).unwrap_or_else(|| "—".into())
}

pub fn modified_label(entry: &FileEntry) -> String {
    date_label(entry.modified)
}

pub fn date_label(time: Option<SystemTime>) -> String {
    time.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|age| i64::try_from(age.as_secs()).ok())
        .and_then(|secs| glib::DateTime::from_unix_local(secs).ok())
        .and_then(|date| date.format("%b %d, %Y %H:%M").ok())
        .map(String::from)
        .unwrap_or_else(|| "—".into())
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
