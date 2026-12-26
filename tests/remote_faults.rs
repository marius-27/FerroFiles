//! Transfers with a server that misbehaves. It is simulated by a local
//! folder, so each fault happens exactly where the test wants it.

use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use ferrofiles::operations::CancelToken;
use ferrofiles::remote::{
    Attributes, Backend, Capabilities, RemoteEntry, RemoteError, RemoteKind, RemotePath,
    RemoteReport, Sink, Source, download, upload,
};
use tempfile::TempDir;

#[derive(Default, Clone, Copy, PartialEq)]
enum Fault {
    #[default]
    None,
    /// The connection breaks after this many bytes.
    BreakAfter(usize),
    /// Files are larger than announced.
    SizeTooSmall,
    /// Files end early.
    Short,
    /// The file changes while it is read.
    Changes,
    /// Written files are cut short without an error.
    LosesData,
    /// The final rename finds that somebody else took the name.
    NameTaken,
    /// Everything is setuid and writable by all.
    WildModes,
}

struct Fake {
    root: PathBuf,
    fault: Fault,
    broken: bool,
    reads: usize,
}

impl Fake {
    fn local(&self, path: &RemotePath) -> PathBuf {
        let relative = path.as_bytes().strip_prefix(b"/").unwrap();
        self.root.join(std::ffi::OsStr::from_bytes(relative))
    }

    fn usable(&self) -> Result<(), RemoteError> {
        if self.broken {
            Err(RemoteError::Disconnected("gone".into()))
        } else {
            Ok(())
        }
    }
}

fn failure(error: std::io::Error) -> RemoteError {
    match error.kind() {
        std::io::ErrorKind::NotFound => RemoteError::NotFound,
        std::io::ErrorKind::AlreadyExists => RemoteError::AlreadyExists,
        _ => RemoteError::Refused(error.to_string()),
    }
}

impl Backend for Fake {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            trash: false,
            watch: false,
            sync: false,
        }
    }

    fn set_cancel(&mut self, _: CancelToken) {}

    fn home(&mut self) -> Result<RemotePath, RemoteError> {
        Ok(RemotePath::root())
    }

    fn list(&mut self, folder: &RemotePath) -> Result<(Vec<RemoteEntry>, usize), RemoteError> {
        self.usable()?;
        let mut entries = Vec::new();
        for entry in fs::read_dir(self.local(folder)).map_err(failure)? {
            let name = entry.map_err(failure)?.file_name();
            entries.push(self.metadata(&folder.join(name.as_bytes()).unwrap())?);
        }
        Ok((entries, 0))
    }

    fn metadata(&mut self, path: &RemotePath) -> Result<RemoteEntry, RemoteError> {
        self.usable()?;
        let metadata = fs::symlink_metadata(self.local(path)).map_err(failure)?;
        let kind = if metadata.is_dir() {
            RemoteKind::Folder
        } else if metadata.is_symlink() {
            RemoteKind::Link
        } else {
            RemoteKind::File
        };
        let size = match self.fault {
            Fault::SizeTooSmall if kind == RemoteKind::File => metadata.len() / 2,
            Fault::Changes if self.reads > 0 => metadata.len() + 1,
            _ => metadata.len(),
        };
        let mode = match self.fault {
            Fault::WildModes => 0o6777,
            _ => metadata.mode(),
        };
        Ok(RemoteEntry {
            path: path.clone(),
            kind,
            size,
            modified: metadata.modified().ok(),
            mode: Some(mode),
        })
    }

    fn read_link(&mut self, path: &RemotePath) -> Result<Vec<u8>, RemoteError> {
        let target = fs::read_link(self.local(path)).map_err(failure)?;
        Ok(target.as_os_str().as_bytes().to_vec())
    }

    fn read(&mut self, path: &RemotePath, sink: &mut Sink<'_>) -> Result<(), RemoteError> {
        self.usable()?;
        self.reads += 1;
        let mut data = fs::read(self.local(path)).map_err(failure)?;
        if self.fault == Fault::Short {
            data.truncate(data.len() / 2);
        }
        for (index, block) in data.chunks(1000).enumerate() {
            if let Fault::BreakAfter(limit) = self.fault
                && index * 1000 >= limit
            {
                self.broken = true;
                return self.usable();
            }
            sink(index as u64 * 1000, block)?;
        }
        Ok(())
    }

    fn write_new(
        &mut self,
        path: &RemotePath,
        source: &mut Source<'_>,
        attributes: Attributes,
    ) -> Result<(), RemoteError> {
        self.usable()?;
        let mut file = fs::File::create_new(self.local(path)).map_err(failure)?;
        let (mut written, mut block) = (0, vec![0; 1000]);
        loop {
            let length = source(&mut block)?;
            if length == 0 {
                break;
            }
            if let Fault::BreakAfter(limit) = self.fault
                && written >= limit
            {
                self.broken = true;
                return self.usable();
            }
            if self.fault != Fault::LosesData || written == 0 {
                file.write_all(&block[..length]).map_err(failure)?;
            }
            written += length;
        }
        self.set_attributes(path, attributes)
    }

    fn create_folder(&mut self, path: &RemotePath) -> Result<(), RemoteError> {
        self.usable()?;
        fs::create_dir(self.local(path)).map_err(failure)
    }

    fn create_link(&mut self, path: &RemotePath, target: &[u8]) -> Result<(), RemoteError> {
        let target = std::ffi::OsStr::from_bytes(target);
        std::os::unix::fs::symlink(target, self.local(path)).map_err(failure)
    }

    fn set_attributes(&mut self, path: &RemotePath, new: Attributes) -> Result<(), RemoteError> {
        let mode = fs::Permissions::from_mode(new.mode);
        fs::set_permissions(self.local(path), mode).map_err(failure)
    }

    fn rename(&mut self, from: &RemotePath, to: &RemotePath) -> Result<(), RemoteError> {
        self.usable()?;
        if self.fault == Fault::NameTaken {
            fs::write(self.local(to), "theirs").unwrap();
        }
        if self.local(to).exists() {
            return Err(RemoteError::AlreadyExists);
        }
        fs::rename(self.local(from), self.local(to)).map_err(failure)
    }

    fn remove_file(&mut self, path: &RemotePath) -> Result<(), RemoteError> {
        self.usable()?;
        fs::remove_file(self.local(path)).map_err(failure)
    }

    fn remove_folder(&mut self, path: &RemotePath) -> Result<(), RemoteError> {
        self.usable()?;
        fs::remove_dir(self.local(path)).map_err(failure)
    }
}

fn names(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).unwrap();
    let mut names: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// "tree" with two files, on one side; the other side is empty.
fn sides(fault: Fault) -> (TempDir, Fake, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let (remote, here) = (tmp.path().join("remote"), tmp.path().join("here"));
    fs::create_dir(&remote).unwrap();
    fs::create_dir(&here).unwrap();
    let fake = Fake {
        root: remote,
        fault,
        broken: false,
        reads: 0,
    };
    (tmp, fake, here)
}

fn fill(dir: &Path) {
    fs::create_dir_all(dir.join("tree/sub")).unwrap();
    fs::write(dir.join("tree/first"), vec![1; 5000]).unwrap();
    fs::write(dir.join("tree/sub/second"), vec![2; 5000]).unwrap();
}

fn get(fault: Fault) -> (TempDir, RemoteReport, PathBuf) {
    let (tmp, mut fake, here) = sides(fault);
    fill(&fake.root);
    let source = RemotePath::new(b"/tree").unwrap();
    let token = CancelToken::new();
    let report = download(&mut fake, &[source], &here, &token, &mut |_| {});
    (tmp, report, here)
}

fn put(fault: Fault) -> (TempDir, RemoteReport, PathBuf) {
    let (tmp, mut fake, here) = sides(fault);
    fill(&here);
    let source = here.join("tree");
    let root = RemotePath::root();
    let token = CancelToken::new();
    let report = upload(&mut fake, &[source], &root, &token, &mut |_| {});
    assert_eq!(names(&here.join("tree")), ["first", "sub"], "source kept");
    (tmp, report, fake.root)
}

#[test]
fn without_faults_both_directions_work() {
    let (_tmp, report, here) = get(Fault::None);
    assert_eq!((report.done, report.failed.len()), (1, 0));
    assert_eq!(report.created, [here.join("tree")]);
    assert_eq!(fs::read(here.join("tree/sub/second")).unwrap(), [2; 5000]);
    let (_tmp, report, there) = put(Fault::None);
    assert_eq!((report.done, report.failed.len()), (1, 0));
    assert_eq!(fs::read(there.join("tree/first")).unwrap(), [1; 5000]);
}

#[test]
fn bad_downloads_leave_nothing() {
    for (name, fault) in [
        ("break", Fault::BreakAfter(3000)),
        ("small", Fault::SizeTooSmall),
        ("short", Fault::Short),
        ("changes", Fault::Changes),
    ] {
        let (_tmp, report, here) = get(fault);
        assert_eq!((report.done, report.failed.len()), (0, 1), "{name}");
        let error = &report.failed[0].1;
        match fault {
            Fault::BreakAfter(_) => assert!(matches!(error, RemoteError::Disconnected(_))),
            _ => assert!(matches!(error, RemoteError::Changed(_)), "{name}: {error}"),
        }
        assert_eq!(names(&here), [""; 0], "{name}");
    }
}

#[test]
fn permissions_from_the_server_are_reduced() {
    let (_tmp, report, here) = get(Fault::WildModes);
    assert_eq!(report.done, 1);
    let mode = fs::metadata(here.join("tree/first")).unwrap().mode();
    assert_eq!(mode & 0o7777, 0o755);
}

#[test]
fn bad_uploads_are_cleaned_up() {
    let (_tmp, report, there) = put(Fault::LosesData);
    assert_eq!(report.done, 0);
    assert!(matches!(report.failed[0].1, RemoteError::Refused(_)));
    assert_eq!(names(&there), [""; 0]);

    let (_tmp, report, there) = put(Fault::NameTaken);
    assert_eq!(report.failed[0].1, RemoteError::AlreadyExists);
    assert_eq!(names(&there), ["tree"]);
    assert_eq!(fs::read_to_string(there.join("tree")).unwrap(), "theirs");
}

#[test]
fn what_a_broken_upload_leaves_is_named() {
    let (_tmp, report, there) = put(Fault::BreakAfter(3000));
    assert_eq!(report.done, 0);
    let left = names(&there);
    assert_eq!(left.len(), 1, "nothing under the real name: {left:?}");
    let text = report.summary("Uploaded", 1);
    assert!(text.contains(&left[0]), "{text}");
    assert!(left[0].starts_with('.'));
}
