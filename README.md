# FerroFiles

Dual-pane file manager for Linux, written in Rust with GTK4 (gtk-rs).

![Two folders side by side, with tabs](data/screenshot.png)

> Status: version 1.1.0. Read the known limitations below before using it on
> important data.

## Features

- Two independent panes with breadcrumbs, typed paths (`~` works), back/forward
  history, sorting by name, size, date or type, and a hidden-files toggle.
- Independent tabs in each pane, each with its own folder and history.
- Preferences for new tabs (hidden files, sorting). Open tabs and the window
  size come back at the next start (this can be turned off).
- Properties: type, size, dates, link target, owner and permissions (read-only).
- Folders update by themselves when another program changes them.
- New folder, rename, copy and move between panes (files, folders, links),
  move to the trash. There is no permanent delete.
- Rename many items at once: replace text or number them, with a preview of
  every new name. Nothing is renamed while any name collides or is invalid.
- Compare the folders of the two panes by name, type, size and date and, on
  request, by reading the files. Nothing is changed.
- Files on a server (SFTP): browse, download and upload.
- Create ZIP archives, and view and extract them into a new folder.
- Long copies and moves show progress and can be cancelled.
- Recursive search by name below the current folder (`*` and `?` wildcards),
  with results as they are found. Activating a result opens its folder.

## Keyboard shortcuts

Shortcuts act on the active pane (highlighted border). Keys typed into a text
field, such as the path field, are left to the field.

| Key | Action |
| --- | --- |
| Tab | Switch pane (from a file list; elsewhere, next control) |
| Shift+Tab | Previous control: from a file list to its path bar, tabs and the toolbar |
| Ctrl+L | Type a path |
| Enter | Open folder / open file in its default application |
| Alt+Up | Parent folder |
| Alt+Left / Alt+Right | Back / forward |
| Ctrl+R | Refresh |
| F2 | Rename; with several items selected, preview and rename them all |
| Shift+F2 | Compare the folders of the two panes |
| Alt+F5 | Create a ZIP archive of the selection in the other pane |
| Alt+F9 | View the selected archive and extract it to the other pane |
| F5 | Copy to the other pane |
| F6 | Move to the other pane |
| F7 | New folder |
| Delete | Move to the trash (with confirmation) |
| Ctrl+T / Ctrl+W | New tab with the same folder / close tab |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab (also Ctrl+PageDown / Ctrl+PageUp) |
| Alt+Enter | Properties of the selected item, or of the folder |
| Ctrl+K | Files on a server |
| Ctrl+, | Preferences |
| Ctrl+F | Search (type, then Enter) |
| Esc | Cancel the running operation, stop or close search results, otherwise clear the selection |

Mouse back/forward side buttons also work in each pane.

## Safety rules

- Nothing is ever overwritten. Name conflicts are reported and both items are kept.
- Copies are written to a temporary file and published only when complete.
  A failed or cancelled copy removes only what it created.
- A move between disks copies, verifies the copy, and only then removes the
  source. If the source cannot be removed, that is reported and the copy stays.
- Symbolic links are copied as links and never followed. Copying a folder into
  itself is refused.
- Archives are extracted into a new folder that appears only when everything
  succeeded. An archive is refused as a whole, before anything is written, if
  any entry has an absolute path or `..`, is a link leading outside, goes
  through a link, is a special file, or appears twice; also if its contents
  would not fit on the disk or are suspiciously large (over 1 GiB and over 200
  times the archive).
- Servers are reached with the system's `ssh`, using your keys, agent,
  `known_hosts` and `~/.ssh/config`. An unknown server is trusted only after you
  confirm its fingerprint, and one whose key changed is refused. Passwords go
  only to `ssh`; they are not saved or logged. No commands are run on the
  server.
- Downloads and uploads follow the same rules as copies: nothing is replaced and
  incomplete files never get the real name. If the connection breaks during an
  upload, a hidden `.ferrofiles-….part` may stay on the server; the message says
  so.
- The trash uses GIO (freedesktop.org trash). Where a filesystem has no usable
  trash, the operation fails and the files stay where they are.

## Settings

Preferences are saved in `~/.config/ferrofiles/config.toml` (or under
`$XDG_CONFIG_HOME`). A missing file means default settings. An invalid file is
ignored with a message; it is kept as `config.toml.invalid` when new
preferences are saved.

Open tabs and the window size are saved in
`~/.local/state/ferrofiles/session.toml` (or under `$XDG_STATE_HOME`). Tabs
whose folder no longer exists open its nearest existing parent. Back/forward
history is not saved. Only the first window restores and saves its tabs.

## Known limitations (1.1.0)

- **Search** matches names only, not file contents. It does not follow
  symbolic links, skips `/proc` and `/sys`, and stops at 10,000 results.
- **Conflicts** are never resolved automatically: an item whose name exists at
  the destination is skipped and reported. There is no overwrite, rename or
  merge option yet.
- **No permanent delete and no undo.** Restore trashed items from the
  desktop's trash.
- **Copies keep** file contents, permissions and modification time (folders
  keep permissions). They do **not** keep ownership, extended attributes or
  ACLs. Hard links become separate files. Sockets, pipes and device files are
  not copied.
- **Moves between disks** check that every copied file has the expected size,
  and that the source has not changed since, before removing the source. They do not compare contents byte by byte.
- **Trash** works only where the filesystem supports it (the home disk and
  most removable drives). Elsewhere the operation is refused.
- **Renaming many items** cannot be undone. If some fail, for example because a
  name was taken in the meantime, the others stay renamed and the message says
  how many.
- **Comparing folders** looks at their direct entries, not inside subfolders,
  and does not follow links. The same size and date does not mean the same
  content; only “Compare contents” tells.
- **Archives:** only ZIP, without passwords, using “deflate” or no compression.
  An archive cannot be changed, browsed like a folder or extracted in part.
  Names that are not UTF-8 cannot be stored, dates are kept to two seconds, and
  extracted files are never writable by other users.
- **Properties are read-only:** permissions and ownership cannot be changed,
  and the total size of a folder is not calculated.
- **Accessibility** covers keyboard use, names for screen readers and text
  contrast. It has not been tried with a screen reader yet, and there is no
  light or high-contrast theme.
- **Servers:** only SFTP, in a separate window: panes, tabs, search and archives
  work with local files. Files on a server can be downloaded and uploaded, not
  renamed or deleted there. Servers are not remembered, and an interrupted
  transfer starts again from the beginning.
- **No other network locations** (SMB, MTP), unless the system mounts them.
- **Live updates** depend on the filesystem: some network and FUSE mounts do
  not report changes made elsewhere. Use Ctrl+R there. Search results are never
  updated by themselves.
- **No clipboard, drag and drop or context menu** yet; use the buttons or F5/F6.
- **UI testing is mostly manual:** the automated tests cover the logic and a
  few window scenarios (see the manual smoke test).

## Requirements

- Rust stable (installed with `rustup`), with `rustfmt` and `clippy`
- `ssh` (OpenSSH 8.4 or newer), only for files on a server
- GTK **4.20 or newer** with development headers, plus `pkg-config`
  - Arch / CachyOS: `sudo pacman -S gtk4 pkgconf base-devel`
  - Fedora: `sudo dnf install gtk4-devel pkgconf-pkg-config gcc`
  - Debian / Ubuntu: `sudo apt install libgtk-4-dev pkg-config build-essential`
    (check that your release ships GTK ≥ 4.20)

Check your GTK version: `pkg-config --modversion gtk4`

## Build and run

```sh
cargo run              # debug build
cargo build --release  # optimized binary in target/release/ferrofiles
```

## Install

For your user only, into `~/.local` (which must be in your `PATH`, as
`~/.local/bin`):

```sh
make install      # also upgrades an older version
make uninstall    # keeps your settings
```

For everybody: `make`, then `sudo make install PREFIX=/usr/local`.

FerroFiles does not become the default file manager of the system.

### Flatpak

There is no package on Flathub yet. To build and install it for your user, with
`org.flatpak.Builder`, `org.gnome.Platform//51`, `org.gnome.Sdk//51` and
`org.freedesktop.Sdk.Extension.rust-stable//26.08` installed from Flathub:

```sh
flatpak run org.flatpak.Builder --user --install --force-clean \
  flatpak-build flatpak/io.github.marius_27.FerroFiles.yml
flatpak run io.github.marius_27.FerroFiles
```

The package can use your files, `/mnt`, `/run/media` and `/tmp`. It may use the
network and your SSH agent, only for servers you connect to. Inside it, system folders such as `/usr` and `/etc` are the
package's own; the real ones are below `/run/host`. The trash is your normal
desktop trash. Settings are kept apart from those of a `make install`, in
`~/.var/app/io.github.marius_27.FerroFiles`.

All crates are pinned by checksum in `flatpak/cargo-sources.json`; run
`flatpak/cargo-sources.py` after changing `Cargo.lock`.

## Checks

```sh
cargo fmt --all -- --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test
```

Automated tests cover the logic: listing, sorting, names, navigation history,
create/rename, copy/move (conflicts, cancellation, cross-device fallback,
links) and the trash. Every test works only inside temporary directories.
Trash tests point `HOME` and `XDG_DATA_HOME` there, so your real trash is not
touched. `tests/mvp_scenario.rs` runs the whole MVP workflow through the
same jobs the UI uses.

A few tests drive the real window. They need a display, so they are skipped
unless asked for. This runs them in a virtual desktop session that does not
touch yours (needs KWin); see the script for X11, high-DPI and theme options:

```sh
scripts/ui-tests.sh
```

One test fills up a disk. Give it a small one of its own:

```sh
cargo test --test reliability --no-run   # prints the path of the test program
unshare -Urm sh -c 'mount -t tmpfs -o size=8m tmpfs /mnt &&
  FERROFILES_SMALL_DISK=/mnt <test program> --ignored'
```

## Performance

Measured on one computer (btrfs SSD, release build), to compare changes with:

| | 1,000 | 10,000 | 100,000 files |
| --- | --- | --- | --- |
| Read a folder | 1 ms | 12 ms | 127 ms |
| Sort by name | 0.7 ms | 9 ms | 150 ms |
| Open in the window, until shown | 43 ms | 63 ms | 390 ms |

Copying a folder of 2,000 small files takes about 0.4 s. Many loose files
selected together are slower, about 1.5 ms each, because each one is written
safely to the disk on its own. The first window drawn after
installation can take a second longer while the graphics driver prepares.

```sh
cargo test --release --test performance -- --ignored --nocapture
```

## Tested environments

The window tests pass with GTK 4.24 in a virtual KWin session: Wayland, X11
(through Xwayland), 200% scale, and with GTK's light theme or KDE's Breeze set
for the desktop. **Not tested:** GNOME and other desktops, fractional scaling,
several monitors, touch screens, right-to-left languages, screen readers, and
network drives.

## Manual smoke test

Most of the UI is not covered by automated tests. Before a release, run
through this list in a real desktop session, inside a scratch folder
(for example `~/ferrofiles-test` with a few files, a subfolder and a
hidden file):

1. **Browse:** open folders with double-click and Enter. Use the breadcrumbs,
   the pencil (type `~` and a path, then Enter, or Esc to cancel), Back/Forward
   and the mouse side buttons.
2. **Panes:** click and Tab switch the active pane. The toolbar and shortcuts
   act only on the highlighted pane.
3. **Sort and select:** click column headers (the arrow flips). Ctrl/Shift
   select several items; the status bar shows the count and size. The eye
   toggle shows hidden files and keeps the selection.
4. **New folder / rename:** F7 and F2. A name with `/` is refused in the
   dialog; an existing name is refused with a message and nothing changes.
   With several items selected, F2 shows a preview; try a rule that makes two
   equal names, then a good one.
5. **Compare:** with two different folders, Shift+F2 lists what differs.
   “Compare contents” reads files of the same size; closing the window stops it.
6. **Archives:** Alt+F5 makes a ZIP of the selection in the other pane; Alt+F9
   on it shows the contents and extracts them. Open it in another program too.
7. **Server:** Ctrl+K, connect to a server you know. Compare the fingerprint the
   first time, try a wrong password, then download and upload a folder.
8. **Copy / move:** with two different folders, F5 and F6 show source and
   destination before starting. Repeating a copy reports "already exists" and
   changes nothing.
9. **Progress and cancel:** copy a large file (1 GB or more). The panel shows
   percent and bytes; Cancel or Esc leaves nothing partial in the destination.
10. **Trash:** Delete asks first, then the items appear in the desktop's trash
   (Dolphin/Nautilus `trash:/`) with their original location and can be
   restored. Repeat on a USB stick: it should use the stick's
   `.Trash-<uid>` folder, or report that no trash is available there.
11. **Errors:** open a folder without permission (for example `/root`); an
   error appears and the pane stays usable.
12. **Open file:** Enter on a file opens it in its default application.
13. **Search:** Ctrl+F, type `*.txt`, then Enter. Results appear while the
    search runs, and Stop or Esc ends it. Activating a result shows it selected
    in its folder. While results are shown, Copy/Move/Rename/Trash are disabled.
14. **Tabs:** Ctrl+T, go somewhere else, then Ctrl+Tab. Each tab keeps its own
    folder, history and selection. Ctrl+W, the tab's close button and a middle
    click close it; the last tab of a pane stays.
15. **Session:** open a few tabs, resize the window, close it and start again:
    everything is back. Delete one of those folders first and its tab opens the
    parent, with a message.
16. **Live updates:** with a folder open, create, rename and delete files in it
    from a terminal. The list follows within a second or two, and the
    selection, scroll position and a half-typed path stay as they were.
17. **Keyboard and screen reader:** without the mouse, use Shift+Tab from a list
    to reach every button; the focused control has a visible outline. With Orca
    running, buttons with only an icon are read by name, and messages under the
    list are announced.

## License

FerroFiles is free software under the GNU General Public License, version 3 or
(at your option) any later version; see [LICENSE](LICENSE). It comes with no
warranty.
