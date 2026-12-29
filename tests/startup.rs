//! Black-box checks against the same standalone binary users invoke.
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_dn7-distribution");
const TIMEOUT: Duration = Duration::from_secs(8);

struct Site(PathBuf);
impl Site {
    fn empty() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "dn7-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn config(&self, text: &str) {
        fs::write(self.0.join("site.toml"), text).unwrap();
    }
    fn command(&self, mode: &str) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.current_dir(&self.0)
            .args([mode, "--config", "site.toml"]);
        cmd
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Process(Child);
impl Process {
    fn start(mut cmd: Command) -> Self {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        // On Linux a parallel fork can briefly retain a writable descriptor
        // for the just-copied executable. Retry only the pre-exec ETXTBSY.
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match cmd.spawn() {
                Ok(child) => return Self(child),
                Err(error)
                    if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("cannot start test binary: {error}"),
            }
        }
    }
    fn finish(mut self) -> Output {
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "process did not exit");
            thread::sleep(Duration::from_millis(15));
        };
        let mut stdout = Vec::new();
        if let Some(mut pipe) = self.0.stdout.take() {
            pipe.read_to_end(&mut stdout).unwrap();
        }
        let mut stderr = Vec::new();
        self.0
            .stderr
            .take()
            .unwrap()
            .read_to_end(&mut stderr)
            .unwrap();
        Output {
            status,
            stdout,
            stderr,
        }
    }
    fn ready(&mut self) -> SocketAddr {
        let mut reader = BufReader::new(self.0.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let _ = tx.send(line);
        });
        let line = rx.recv_timeout(TIMEOUT).expect("server startup timed out");
        let addr: SocketAddr = line
            .trim()
            .strip_prefix("Listening on http://")
            .expect("server did not start")
            .parse()
            .unwrap();
        assert!(addr.ip().is_loopback() && addr.port() != 0);
        addr
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
fn check_is_read_only_and_never_binds() {
    let site = Site::empty();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = format!("[server]\nlisten = '{}'\n", taken.local_addr().unwrap());
    site.config(&config);
    let result = Process::start(site.command("check")).finish();
    assert!(result.status.success(), "{:?}", result);
    assert_eq!(fs::read_dir(&site.0).unwrap().count(), 1);
    assert_eq!(
        fs::read_to_string(site.0.join("site.toml")).unwrap(),
        config
    );
    let result = Process::start(site.command("serve")).finish();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("bind"));
}

#[test]
fn both_modes_reject_missing_or_invalid_configuration_without_echoing_values() {
    let site = Site::empty();
    for mode in ["check", "serve"] {
        let out = Process::start(site.command(mode)).finish();
        assert_eq!(out.status.code(), Some(78));
        assert!(!out.stderr.is_empty());
    }
    for bad in [
        "",
        "[server]",
        "[server]\nlisten = 42",
        "[server]\nlisten = 'wrong:secret-value'",
        "[server]\nlisten = '127.0.0.1:65536'",
        "[server]\nlisten = '127.0.0.1:8080'\nextra = 'secret-value'",
        "[alien]\n[server]\nlisten = '127.0.0.1:8080'",
        "[server]\nlisten = '127.0.0.1:8080'\nlisten = '127.0.0.1:8100'",
        "[server]\nlisten = 'secret-value",
    ] {
        site.config(bad);
        for mode in ["check", "serve"] {
            let out = Process::start(site.command(mode)).finish();
            assert_eq!(out.status.code(), Some(78), "{bad}: {out:?}");
            assert!(out.stdout.is_empty() && !out.stderr.is_empty());
            assert!(!String::from_utf8_lossy(&out.stderr).contains("secret-value"));
        }
    }
}

#[test]
fn rejects_invalid_commands_and_arguments() {
    for args in [
        &["serve", "site.toml"][..],
        &["check", "--config"],
        &["start", "--config", "site.toml"],
        &["serve", "--config", "site.toml", "extra"],
    ] {
        let mut command = Command::new(BIN);
        command.args(args);
        let result = Process::start(command).finish();
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains("--config"));
    }
}

fn get(addr: SocketAddr, path: &str) -> (String, String) {
    let mut s = TcpStream::connect_timeout(&addr, TIMEOUT).unwrap();
    s.set_read_timeout(Some(TIMEOUT)).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    s.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (head.to_lowercase(), body.to_owned())
}

const LOCAL: &str = "[server]\nlisten = '127.0.0.1:0'\n";

#[test]
fn direct_run_initializes_once_and_reuses_the_executable_directory() {
    let install = Site::empty();
    let unrelated = Site::empty();
    let bin = install.0.join(format!(
        "dn7-distribution-v{}-linux-{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    ));
    fs::copy(BIN, &bin).unwrap();
    let config = install.0.join("config.toml");
    fs::write(&config, LOCAL).unwrap();
    let start = |input| {
        let mut command = Command::new(&bin);
        command.current_dir(&unrelated.0).stdin(input);
        Process::start(command)
    };
    let mut bad = start(Stdio::piped());
    bad.0.stdin.take().unwrap().write_all(b"short\n").unwrap();
    assert!(!bad.finish().status.success());
    let mut first = start(Stdio::piped());
    first
        .0
        .stdin
        .take()
        .unwrap()
        .write_all(b"local-site-password\n")
        .unwrap();
    assert_eq!(get(first.ready(), "/healthz").1, "ok\n");
    drop(first);

    let key = install.0.join("data/signing.key");
    let identity = fs::read(&key).unwrap();
    let db = rusqlite::Connection::open(install.0.join("data/distribution.sqlite3")).unwrap();
    let admin = || {
        db.query_row("SELECT username,password FROM admin", [], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .unwrap()
    };
    let original = admin();
    assert_eq!(original.0, "admin");
    db.execute("UPDATE admin SET username='owner'", []).unwrap();
    let mut second = start(Stdio::null());
    assert!(get(second.ready(), "/admin/").0.contains("200 ok"));
    assert_eq!(admin(), ("owner".to_owned(), original.1));
    assert_eq!(identity, fs::read(key).unwrap());
    assert_eq!(fs::read_to_string(&config).unwrap(), LOCAL);
    assert_eq!(fs::read_dir(&unrelated.0).unwrap().count(), 0);
    drop(second);
    fs::write(&config, "invalid").unwrap();
    assert_eq!(start(Stdio::null()).finish().status.code(), Some(78));
    assert_eq!(fs::read_to_string(config).unwrap(), "invalid");
}

#[test]
fn embedded_empty_site_and_health_work_from_an_empty_directory() {
    let site = Site::empty();
    site.config(LOCAL);
    let mut server = Process::start(site.command("serve"));
    let addr = server.ready();
    let (head, body) = get(addr, "/healthz");
    assert!(head.starts_with("http/1.1 200 "));
    assert!(head.contains("cache-control: no-store"));
    assert_eq!(body, "ok\n");
    let (head, home) = get(addr, "/");
    assert!(head.starts_with("http/1.1 200 ") && head.contains("text/html"));
    assert!(home.contains("No projects"));
    assert!(home.contains("https://github.com/Digital-Network-7/DN7-Distribution"));
    for (path, mime) in [
        ("/assets/download.css", "text/css"),
        ("/assets/download-i18n.js", "javascript"),
        ("/assets/dn7.svg", "image/svg+xml"),
        ("/assets/directory.svg", "image/svg+xml"),
    ] {
        assert!(home.contains(path));
        let (head, body) = get(addr, path);
        assert!(head.starts_with("http/1.1 200 ") && head.contains(mime) && !body.is_empty());
    }
    for path in [
        "/site.toml",
        "/assets/site.toml",
        "/en/",
        "/admin/unknown",
        "/api/v1/unknown",
    ] {
        assert!(get(addr, path).0.starts_with("http/1.1 404 "), "{path}");
    }
    assert!(site.0.join("data/distribution.sqlite3").is_file());
    assert!(get(addr, "/admin/").0.starts_with("http/1.1 200 "));
    assert!(get(addr, "/api/v1/releases").0.starts_with("http/1.1 401 "));
}

#[cfg(unix)]
#[test]
fn termination_signals_shut_the_server_down_successfully() {
    for signal in ["-TERM", "-INT"] {
        let site = Site::empty();
        site.config(LOCAL);
        let mut server = Process::start(site.command("serve"));
        let addr = server.ready();
        assert_eq!(get(addr, "/healthz").1, "ok\n");
        assert!(
            Command::new("kill")
                .arg(signal)
                .arg(server.0.id().to_string())
                .status()
                .unwrap()
                .success()
        );
        let out = server.finish();
        assert!(out.status.success(), "{signal}: {out:?}");
    }
}

#[test]
fn accepts_the_example_and_ipv6_addresses_and_limits_file_size() {
    let site = Site::empty();
    for valid in [
        include_str!("../config.example.toml"),
        "[server]\nlisten = '[::1]:8080'",
    ] {
        site.config(valid);
        assert!(
            Process::start(site.command("check"))
                .finish()
                .status
                .success()
        );
    }
    let file = site.0.join("site.toml");
    let mut bytes = LOCAL.as_bytes().to_vec();
    bytes.resize(65536, b' ');
    fs::write(&file, &bytes).unwrap();
    assert!(
        Process::start(site.command("check"))
            .finish()
            .status
            .success()
    );
    bytes.push(b' ');
    for invalid in [bytes, vec![0xff, 0xfe]] {
        fs::write(&file, invalid).unwrap();
        assert_eq!(
            Process::start(site.command("check")).finish().status.code(),
            Some(78)
        );
    }
}
