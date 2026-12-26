//! SFTP against a real OpenSSH server that is started for the test, only on
//! this computer, with keys made for the test. The user's own SSH settings
//! are not read or changed. Without `sshd` these tests are skipped, except
//! in CI.

use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::net::TcpListener;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use ferrofiles::operations::CancelToken;
use ferrofiles::remote::askpass::Question;
use ferrofiles::remote::{
    Backend, RemoteError, RemoteKind, RemotePath, Server, Sftp, SshOptions, download, upload,
};
use tempfile::TempDir;

struct TestServer {
    tmp: TempDir,
    process: Child,
    port: u16,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(program: &str, arguments: &[&str]) {
    let status = Command::new(program)
        .args(arguments)
        .stdout(Stdio::null())
        .status();
    assert!(status.unwrap().success(), "{program}");
}

/// Processes started by `parent`, directly or not.
fn descendants(parent: u32) -> Vec<u32> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let pid = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok());
        let stat = fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        let above = stat
            .rsplit(')')
            .next()
            .and_then(|rest| rest.split_whitespace().nth(1)?.parse::<u32>().ok());
        if let (Some(pid), Some(above)) = (pid, above)
            && above == parent
        {
            found.push(pid);
            found.extend(descendants(pid));
        }
    }
    found
}

impl TestServer {
    fn start() -> Option<Self> {
        let sshd = ["/usr/bin/sshd", "/usr/sbin/sshd"];
        let Some(sshd) = sshd.into_iter().find(|path| Path::new(path).exists()) else {
            assert!(std::env::var_os("CI").is_none(), "sshd is needed in CI");
            eprintln!("skipped: no sshd");
            return None;
        };
        let tmp = TempDir::new().unwrap();
        let path = |name: &str| tmp.path().join(name).to_str().unwrap().to_owned();
        for (key, passphrase) in [
            ("host", ""),
            ("user", ""),
            ("locked", "open sesame"),
            ("bad", ""),
        ] {
            run(
                "ssh-keygen",
                &["-q", "-t", "ed25519", "-N", passphrase, "-f", &path(key)],
            );
        }
        let keys = ["user.pub", "locked.pub"].map(|key| fs::read_to_string(path(key)).unwrap());
        fs::write(path("authorized"), keys.concat()).unwrap();
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let pam = if fs::metadata(tmp.path()).unwrap().uid() == 0 {
            "yes"
        } else {
            "no"
        };
        let config = format!(
            "ListenAddress 127.0.0.1:{port}\nHostKey {}\nAuthorizedKeysFile {}\n\
             PidFile none\nStrictModes no\nUsePAM {pam}\nPermitRootLogin yes\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\n\
             Subsystem sftp internal-sftp\n",
            path("host"),
            path("authorized")
        );
        fs::write(path("sshd_config"), config).unwrap();
        let log = fs::File::create(path("sshd.log")).unwrap();
        let process = Command::new(sshd)
            .args(["-D", "-e", "-f", &path("sshd_config")])
            .stdin(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        fs::create_dir(path("files")).unwrap();
        fs::create_dir(path("local")).unwrap();
        let server = Self { tmp, process, port };
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "{}", server.log());
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(server)
    }

    fn stop(&mut self) {
        for pid in descendants(self.process.id()) {
            let _ = Command::new("kill")
                .args(["-9", &pid.to_string()])
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }

    fn log(&self) -> String {
        fs::read_to_string(self.path("sshd.log")).unwrap_or_default()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn remote(&self, name: &str) -> RemotePath {
        let path = self.path("files").join(name);
        RemotePath::new(path.as_os_str().as_encoded_bytes()).unwrap()
    }

    fn options(&self, key: &str) -> SshOptions {
        let mut arguments: Vec<OsString> = vec!["-F".into(), "none".into()];
        for option in [
            format!("UserKnownHostsFile={}", self.path("known").display()),
            "GlobalKnownHostsFile=/dev/null".into(),
            format!("IdentityFile={}", self.path(key).display()),
            "IdentitiesOnly=yes".into(),
            "IdentityAgent=none".into(),
        ] {
            arguments.extend(["-o".into(), option.into()]);
        }
        SshOptions {
            askpass: env!("CARGO_BIN_EXE_ferrofiles").into(),
            arguments,
        }
    }

    /// Connects, answering questions with `answer`; also returns them.
    fn connect(
        &self,
        key: &str,
        answer: impl Fn(&Question) -> Option<String> + Send + 'static,
    ) -> (Result<Sftp, RemoteError>, Vec<Question>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        let server = Server {
            user: None,
            host: "127.0.0.1".into(),
            port: Some(self.port),
        };
        let result = Sftp::connect(
            &server,
            &self.options(key),
            CancelToken::new(),
            move |question| {
                let answer = answer(&question);
                kept.lock().unwrap().push(question);
                answer
            },
        );
        let asked = asked.lock().unwrap().clone();
        (result, asked)
    }

    /// A connection to a server that is already trusted.
    fn trusted(&self) -> Sftp {
        let (result, _) = self.connect("user", |_| Some("yes".into()));
        result.unwrap_or_else(|error| panic!("{error}\n{}", self.log()))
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

#[test]
fn unknown_servers_are_trusted_only_by_the_user() {
    let Some(server) = TestServer::start() else {
        return;
    };
    let (result, asked) = server.connect("user", |_| None);
    assert_eq!(result.err(), Some(RemoteError::HostKeyNotAccepted));
    // The user can compare the fingerprint.
    let [Question::TrustServer(text)] = &asked[..] else {
        panic!("{asked:?}");
    };
    let key = Command::new("ssh-keygen")
        .args(["-l", "-f"])
        .arg(server.path("host.pub"))
        .output()
        .unwrap();
    let key = String::from_utf8(key.stdout).unwrap();
    let fingerprint = key.split_whitespace().nth(1).unwrap();
    assert!(text.contains(fingerprint), "{text}");
    assert!(!server.path("known").exists(), "a refused key is not kept");

    let (result, asked) = server.connect("user", |_| Some("yes".into()));
    assert!(result.is_ok(), "{:?}", result.err());
    assert_eq!(asked.len(), 1);
    // Known from now on.
    let (result, asked) = server.connect("user", |_| None);
    assert!(result.is_ok());
    assert_eq!(asked, []);
}

#[test]
fn a_changed_server_key_is_refused_without_asking() {
    let Some(server) = TestServer::start() else {
        return;
    };
    let key = fs::read_to_string(server.path("bad.pub")).unwrap();
    let known = format!("[127.0.0.1]:{} {key}", server.port);
    fs::write(server.path("known"), &known).unwrap();
    let (result, asked) = server.connect("user", |_| Some("yes".into()));
    assert_eq!(result.err(), Some(RemoteError::HostKeyChanged));
    assert_eq!(asked, []);
    assert_eq!(fs::read_to_string(server.path("known")).unwrap(), known);
}

#[test]
fn logins_can_fail_and_secrets_are_asked_for() {
    let Some(server) = TestServer::start() else {
        return;
    };
    drop(server.trusted());
    let (result, _) = server.connect("bad", |_| None);
    assert!(
        matches!(result, Err(RemoteError::LoginFailed(_))),
        "{:?}",
        result.err()
    );

    let (result, asked) = server.connect("locked", |_| Some("wrong".into()));
    let error = result.err().unwrap();
    assert!(matches!(error, RemoteError::LoginFailed(_)), "{error:?}");
    assert!(!error.to_string().contains("wrong"));
    assert!(asked.iter().all(|q| matches!(q, Question::Secret(_))));
    assert!(!asked.is_empty());

    let (result, asked) = server.connect("locked", |_| Some("open sesame".into()));
    assert!(result.is_ok(), "{:?}", result.err());
    assert_eq!(asked.len(), 1);
}

#[test]
fn folders_are_listed_with_details() {
    let Some(server) = TestServer::start() else {
        return;
    };
    let files = server.path("files");
    fs::write(files.join("țară"), "12345").unwrap();
    fs::create_dir(files.join("folder")).unwrap();
    symlink("folder", files.join("link")).unwrap();
    for index in 0..500 {
        fs::write(files.join(format!("folder/{index}")), "").unwrap();
    }
    let mut sftp = server.trusted();
    let (mut entries, unusable) = sftp.list(&server.remote("")).unwrap();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(unusable, 0);
    let found: Vec<_> = entries
        .iter()
        .map(|e| (e.path.display_name(), e.kind))
        .collect();
    assert_eq!(
        found,
        [
            ("folder".into(), RemoteKind::Folder),
            ("link".into(), RemoteKind::Link),
            ("țară".into(), RemoteKind::File)
        ]
    );
    assert_eq!(entries[2].size, 5);
    assert_eq!(sftp.list(&server.remote("folder")).unwrap().0.len(), 500);
    assert_eq!(
        sftp.list(&server.remote("none")).err(),
        Some(RemoteError::NotFound)
    );
    assert_eq!(sftp.read_link(&server.remote("link")).unwrap(), b"folder");
    assert!(sftp.home().is_ok());
    assert!(!sftp.capabilities().trash);
}

#[test]
fn a_round_trip_keeps_contents_and_details() {
    let Some(server) = TestServer::start() else {
        return;
    };
    let from = server.path("local").join("tree");
    fs::create_dir_all(from.join("deep/er")).unwrap();
    let big: Vec<u8> = (0..5_000_001u32)
        .map(|i| (i.wrapping_mul(i) >> 7) as u8)
        .collect();
    fs::write(from.join("deep/big"), &big).unwrap();
    fs::write(from.join("empty"), "").unwrap();
    fs::set_permissions(from.join("empty"), fs::Permissions::from_mode(0o750)).unwrap();
    let date = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let file = fs::File::options().write(true).open(from.join("empty"));
    file.unwrap().set_modified(date).unwrap();
    symlink("../empty", from.join("deep/link")).unwrap();
    let single = server.path("local").join("single");
    fs::write(&single, "one").unwrap();

    let mut sftp = server.trusted();
    let token = CancelToken::new();
    let sources = [from.clone(), single];
    let report = upload(&mut sftp, &sources, &server.remote(""), &token, &mut |_| {});
    assert_eq!((report.done, report.failed.len()), (2, 0), "{report:?}");
    assert_eq!(names(&server.path("files")), ["single", "tree"]);

    let back = server.path("back");
    fs::create_dir(&back).unwrap();
    let sources = [server.remote("tree"), server.remote("single")];
    let mut last = None;
    let report = download(&mut sftp, &sources, &back, &token, &mut |p| last = Some(p));
    assert_eq!((report.done, report.failed.len()), (2, 0), "{report:?}");
    assert_eq!(names(&back), ["single", "tree"]);
    assert_eq!(last.unwrap().total, Some(5_000_004));
    let tree = back.join("tree");
    assert_eq!(fs::read(tree.join("deep/big")).unwrap(), big);
    assert_eq!(names(&tree.join("deep")), ["big", "er", "link"]);
    assert_eq!(
        fs::read_link(tree.join("deep/link")).unwrap(),
        Path::new("../empty")
    );
    let empty = fs::metadata(tree.join("empty")).unwrap();
    assert_eq!(empty.permissions().mode() & 0o777, 0o750);
    assert_eq!(empty.modified().unwrap(), date);

    // Again: nothing is replaced, in either direction.
    let report = download(&mut sftp, &sources, &back, &token, &mut |_| {});
    assert_eq!(report.done, 0);
    assert!(
        report
            .failed
            .iter()
            .all(|(_, e)| *e == RemoteError::AlreadyExists)
    );
    let report = upload(&mut sftp, &[from], &server.remote(""), &token, &mut |_| {});
    assert_eq!(report.failed[0].1, RemoteError::AlreadyExists);
    assert_eq!(names(&server.path("files")), ["single", "tree"]);
}

#[test]
fn renaming_never_replaces() {
    let Some(server) = TestServer::start() else {
        return;
    };
    let files = server.path("files");
    fs::write(files.join("a"), "a").unwrap();
    fs::write(files.join("b"), "b").unwrap();
    fs::create_dir(files.join("c")).unwrap();
    fs::create_dir(files.join("d")).unwrap();
    let mut sftp = server.trusted();
    for (from, to) in [("a", "b"), ("c", "d"), ("a", "d")] {
        let result = sftp.rename(&server.remote(from), &server.remote(to));
        assert_eq!(result, Err(RemoteError::AlreadyExists), "{from} → {to}");
    }
    assert_eq!(fs::read_to_string(files.join("b")).unwrap(), "b");
    assert_eq!(names(&files), ["a", "b", "c", "d"]);
}

#[test]
fn cancelling_leaves_nothing_and_keeps_the_connection() {
    let Some(server) = TestServer::start() else {
        return;
    };
    let big = server.path("local").join("big");
    fs::write(&big, vec![7; 60_000_000]).unwrap();
    let mut sftp = server.trusted();
    let cancel_midway = || {
        let token = CancelToken::new();
        let stop = token.clone();
        (token, move |progress: ferrofiles::operations::Progress| {
            if progress.done > 0 {
                stop.cancel();
            }
        })
    };
    let (token, mut progress) = cancel_midway();
    let sources = [big.clone()];
    let report = upload(
        &mut sftp,
        &sources,
        &server.remote(""),
        &token,
        &mut progress,
    );
    assert!(report.cancelled, "{report:?}");
    assert_eq!(names(&server.path("files")), [""; 0]);

    fs::rename(&big, server.path("files").join("big")).unwrap();
    let (token, mut progress) = cancel_midway();
    let sources = [server.remote("big")];
    let local = server.path("local");
    let report = download(&mut sftp, &sources, &local, &token, &mut progress);
    assert!(report.cancelled, "{report:?}");
    assert_eq!(names(&local), [""; 0]);

    sftp.set_cancel(CancelToken::new());
    assert_eq!(sftp.list(&server.remote("")).unwrap().0.len(), 1);
}

#[test]
fn a_lost_connection_is_reported_and_leaves_nothing_here() {
    let Some(mut server) = TestServer::start() else {
        return;
    };
    fs::write(server.path("files").join("big"), vec![7; 60_000_000]).unwrap();
    fs::write(server.path("files").join("next"), "x").unwrap();
    let mut sftp = server.trusted();
    let sources = [server.remote("big"), server.remote("next")];
    let local = server.path("local");
    let mut stopped = false;
    let report = download(&mut sftp, &sources, &local, &CancelToken::new(), &mut |p| {
        if p.done > 0 && !stopped {
            stopped = true;
            server.stop();
        }
    });
    assert_eq!(report.done, 0);
    // One report, not one for every item that is left.
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert!(matches!(report.failed[0].1, RemoteError::Disconnected(_)));
    assert_eq!(names(&local), [""; 0]);
    let again = sftp.list(&server.remote(""));
    assert!(matches!(again, Err(RemoteError::Disconnected(_))));
}

#[test]
fn connecting_can_fail_or_be_cancelled() {
    // Accepts connections but never says anything.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut server = Server {
        user: Some("nobody".into()),
        host: "127.0.0.1".into(),
        port: Some(silent.local_addr().unwrap().port()),
    };
    let options = SshOptions {
        askpass: env!("CARGO_BIN_EXE_ferrofiles").into(),
        arguments: ["-F", "none"].map(OsString::from).into(),
    };
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let waiting = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        stop.cancel();
    });
    let start = Instant::now();
    let result = Sftp::connect(&server, &options, cancel, |_| None);
    assert_eq!(result.err(), Some(RemoteError::Cancelled));
    assert!(start.elapsed() < Duration::from_secs(5));
    waiting.join().unwrap();

    // Nobody listens there any more.
    drop(silent);
    let result = Sftp::connect(&server, &options, CancelToken::new(), |_| None);
    let error = result.err().unwrap();
    assert!(error.to_string().contains("refused"), "{error}");
    server.host = "no-such-host.invalid".into();
    let result = Sftp::connect(&server, &options, CancelToken::new(), |_| None);
    assert!(matches!(result, Err(RemoteError::Disconnected(_))));
}

#[test]
fn the_password_helper_needs_the_window() {
    let output = Command::new(env!("CARGO_BIN_EXE_ferrofiles"))
        .arg("Password:")
        .env("FERROFILES_ASKPASS", "/nonexistent/socket")
        .stdout(Stdio::piped())
        .spawn();
    let mut output = output.unwrap();
    assert!(!output.wait().unwrap().success());
    let mut text = String::new();
    output.stdout.unwrap().read_to_string(&mut text).unwrap();
    assert_eq!(text, "");
}
