//! Keyboard shortcuts: which key runs which command.

/// What a shortcut does. Most commands press the matching toolbar or
/// action button, so they follow the same rules as the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Only while a file list has the focus: elsewhere Tab moves between
    /// controls as in any window. Shift+Tab always does, which is the way
    /// from a list to the path bar and the toolbar.
    SwitchPane,
    Parent,
    Back,
    Forward,
    Refresh,
    Rename,
    Copy,
    Move,
    NewFolder,
    Trash,
    /// Cancels the running operation, stops or closes search results,
    /// otherwise clears the selection.
    Cancel,
    /// Moves focus to the search field.
    Find,
    /// Opens the current folder in a new tab of the active pane.
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    Preferences,
    /// Details of the selected entry, or of the folder itself.
    Properties,
    /// Compares the folders of the two panes.
    Compare,
    /// Creates a ZIP archive from the selection.
    CreateArchive,
    /// Shows and extracts the selected archive.
    Extract,
    /// Opens the window for files on a server.
    Server,
    /// Types a path in the path bar.
    EditPath,
}

/// GTK accelerator strings and their commands. Enter (open) is handled by
/// the file list itself.
pub const SHORTCUTS: &[(&str, Command)] = &[
    ("Tab", Command::SwitchPane),
    ("<Alt>Up", Command::Parent),
    ("<Alt>Left", Command::Back),
    ("<Alt>Right", Command::Forward),
    ("<Control>r", Command::Refresh),
    ("F2", Command::Rename),
    ("<Shift>F2", Command::Compare),
    ("<Alt>F5", Command::CreateArchive),
    ("<Alt>F9", Command::Extract),
    ("F5", Command::Copy),
    ("F6", Command::Move),
    ("F7", Command::NewFolder),
    ("Delete", Command::Trash),
    ("KP_Delete", Command::Trash),
    ("Escape", Command::Cancel),
    ("<Control>f", Command::Find),
    ("<Control>t", Command::NewTab),
    ("<Control>w", Command::CloseTab),
    ("<Control>Tab", Command::NextTab),
    ("<Control>Page_Down", Command::NextTab),
    ("<Control><Shift>ISO_Left_Tab", Command::PreviousTab),
    ("<Control>Page_Up", Command::PreviousTab),
    ("<Control>comma", Command::Preferences),
    ("<Control>k", Command::Server),
    ("<Control>l", Command::EditPath),
    ("<Alt>Return", Command::Properties),
    ("<Alt>KP_Enter", Command::Properties),
];

/// The first key for `command`, for tooltips, e.g. "F5".
pub fn key_label(command: Command) -> Option<&'static str> {
    let (accel, _) = SHORTCUTS.iter().find(|(_, c)| *c == command)?;
    Some(match *accel {
        "<Alt>Up" => "Alt+Up",
        "<Alt>Left" => "Alt+Left",
        "<Alt>Right" => "Alt+Right",
        "<Control>r" => "Ctrl+R",
        "<Control>f" => "Ctrl+F",
        "<Control>comma" => "Ctrl+,",
        "<Alt>Return" => "Alt+Enter",
        "<Shift>F2" => "Shift+F2",
        "<Alt>F5" => "Alt+F5",
        "<Alt>F9" => "Alt+F9",
        "<Control>k" => "Ctrl+K",
        "Escape" => "Esc",
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::{Command, SHORTCUTS, key_label};
    use std::collections::HashSet;

    #[test]
    fn every_key_is_bound_once() {
        let mut seen = HashSet::new();
        for (accel, _) in SHORTCUTS {
            assert!(seen.insert(accel.to_lowercase()), "{accel} bound twice");
        }
    }

    #[test]
    fn roadmap_keys_are_bound() {
        let bound = |key: &str| SHORTCUTS.iter().find(|(a, _)| *a == key).map(|(_, c)| *c);
        assert_eq!(bound("Tab"), Some(Command::SwitchPane));
        assert_eq!(bound("<Alt>Up"), Some(Command::Parent));
        assert_eq!(bound("F2"), Some(Command::Rename));
        assert_eq!(bound("F5"), Some(Command::Copy));
        assert_eq!(bound("F6"), Some(Command::Move));
        assert_eq!(bound("F7"), Some(Command::NewFolder));
        assert_eq!(bound("Delete"), Some(Command::Trash));
        assert_eq!(bound("Escape"), Some(Command::Cancel));
        assert_eq!(bound("<Control>r"), Some(Command::Refresh));
    }

    #[test]
    fn key_labels_are_readable() {
        assert_eq!(key_label(Command::Copy), Some("F5"));
        assert_eq!(key_label(Command::Refresh), Some("Ctrl+R"));
        assert_eq!(key_label(Command::Parent), Some("Alt+Up"));
    }
}
