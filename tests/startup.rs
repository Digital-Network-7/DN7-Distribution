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
fn check_and_serve_reject_invalid_configuration_without_echoing_values() {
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
    get_as(addr, path, "localhost")
}

fn get_as(addr: SocketAddr, path: &str, host: &str) -> (String, String) {
    let mut s = TcpStream::connect_timeout(&addr, TIMEOUT).unwrap();
    s.set_read_timeout(Some(TIMEOUT)).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    s.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (head.to_lowercase(), body.to_owned())
}

const LOCAL: &str = "[server]\nlisten = '127.0.0.1:0'\n";

#[test]
fn credential_values_must_use_private_files_and_are_never_echoed() {
    let site = Site::empty();
    for key in [
        "client_id",
        "client_secret",
        "event_secret",
        "admin_group_id",
    ] {
        site.config(&format!(
            "{LOCAL}public_origin='https://dist.example'\n[dn7_id]\n\
            client_id_file='client'\nclient_secret_file='secret'\nevent_secret_file='events'\n\
            {key}='configuration-marker'\n"
        ));
        let out = Process::start(site.command("check")).finish();
        assert_eq!(out.status.code(), Some(78));
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(message.contains("invalid configuration near line"));
        assert!(!message.contains("configuration-marker"));
        assert!(!site.0.join("data").exists());
    }
}

#[test]
fn unconfigured_site_only_serves_public_content_and_never_accepts_local_mode() {
    let site = Site::empty();
    site.config(&format!("{LOCAL}[auth]\nmode='local'\n"));
    assert_eq!(
        Process::start(site.command("check")).finish().status.code(),
        Some(78)
    );
    site.config(LOCAL);
    assert_eq!(
        Process::start(site.command("init")).finish().status.code(),
        Some(2)
    );
    let mut run = Process::start(site.command("serve"));
    let addr = run.ready();
    for host in ["dist.dn7.cn", "localhost", "DIST.DN7.CN.:443"] {
        for path in ["/admin", "/admin/"] {
            let (h, body) = get_as(addr, path, host);
            assert!(h.contains("503 "), "{host}{path}");
            assert!(!body.contains("type=\"password\""));
        }
        assert!(get_as(addr, "/admin/api/me", host).0.contains("401 "));
        assert!(get_as(addr, "/", host).0.contains("200 ok"));
    }
}

#[test]
fn production_origin_refuses_local_credentials_even_on_initial_setup() {
    let site = Site::empty();
    for origin in ["https://dist.dn7.cn", "https://DIST.DN7.CN.:443"] {
        site.config(&format!("{LOCAL}public_origin='{origin}'\n"));
        assert!(
            !Process::start(site.command("check"))
                .finish()
                .status
                .success()
        );
        assert!(!site.0.join("data").exists());
    }
}

#[test]
fn sso_never_falls_back_when_secrets_or_configuration_disappear() {
    let site = Site::empty();
    site.config(&format!("{LOCAL}public_origin='https://dist.dn7.cn'\n[dn7_id]\nclient_id_file='client'\nclient_secret_file='secret'\nevent_secret_file='events'\n"));
    assert!(
        !Process::start(site.command("check"))
            .finish()
            .status
            .success()
    );
    let mut run = Process::start(site.command("serve"));
    let addr = run.ready();
    assert_eq!(get(addr, "/healthz").1, "ok\n");
    assert!(get(addr, "/").0.contains("200 ok"));
    for path in ["/admin", "/admin/"] {
        let (head, body) = get(addr, path);
        assert!(head.contains("503 "));
        assert!(!body.contains("type=\"password\""));
    }
    drop(run);
    site.config(LOCAL);
    let mut run = Process::start(site.command("serve"));
    let addr = run.ready();
    assert!(get(addr, "/admin/").0.contains("503 "));
    assert_eq!(get(addr, "/healthz").1, "ok\n");
    let db = rusqlite::Connection::open(site.0.join("data/distribution.sqlite3")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN ('admin','sessions')",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn direct_run_initializes_once_and_reuses_the_executable_directory() {
    let install = Site::empty();
    let unrelated = Site::empty();
    let bin = install.0.join(format!(
        "dn7-distribution-v{}-linux-{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    ));
    // Linux packaging points this same Rust test at the exact staged artifact.
    // Other runs use an ephemeral port to coexist with developer installations.
    let artifact = std::env::var_os("DN7_TEST_ARTIFACT");
    fs::copy(
        artifact
            .as_deref()
            .unwrap_or_else(|| std::ffi::OsStr::new(BIN)),
        &bin,
    )
    .unwrap();
    let mut version = Command::new(&bin);
    version.arg("--version");
    let info = Process::start(version).finish();
    assert!(info.status.success());
    assert_eq!(
        String::from_utf8(info.stdout).unwrap().trim(),
        concat!("dn7-distribution ", env!("CARGO_PKG_VERSION"))
    );
    let config = install.0.join("config.toml");
    let expected_config = if artifact.is_some() {
        assert!(!config.exists());
        include_str!("../config.example.toml")
    } else {
        fs::write(&config, LOCAL).unwrap();
        LOCAL
    };
    let start = |input| {
        let mut command = Command::new(&bin);
        command.current_dir(&unrelated.0).stdin(input);
        Process::start(command)
    };
    let probe = || {
        let mut process = start(Stdio::null());
        let addr = process.ready();
        assert_eq!(get(addr, "/healthz").1, "ok\n");
        let (h, page) = get(addr, "/");
        assert!(h.starts_with("http/1.1 200 "));
        let resource = page
            .split_once("/assets/download.css?v=")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        assert_eq!(resource.len(), 64);
        assert!(resource.bytes().all(|b| b.is_ascii_hexdigit()));
        let (head, body) = get(addr, "/admin/");
        assert!(head.starts_with("http/1.1 503 ") && head.contains("cache-control: no-store"));
        assert!(!body.contains("type=\"password\""));
        #[cfg(unix)]
        {
            assert!(
                Command::new("kill")
                    .arg("-TERM")
                    .arg(process.0.id().to_string())
                    .status()
                    .unwrap()
                    .success()
            );
            let output = process.finish();
            assert!(output.status.success());
            let message = String::from_utf8_lossy(&output.stderr);
            assert!(
                message.contains("DN7 ID") && !message.contains("Admin console:"),
                "{message}"
            );
        }
    };
    probe();

    let key = install.0.join("data/signing.key");
    let identity = fs::read(&key).unwrap();
    let db = rusqlite::Connection::open(install.0.join("data/distribution.sqlite3")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN ('admin','sessions')",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    probe();
    assert_eq!(identity, fs::read(key).unwrap());
    assert_eq!(fs::read_to_string(&config).unwrap(), expected_config);
    assert_eq!(fs::read_dir(&unrelated.0).unwrap().count(), 0);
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
    assert!(home.contains("href=\"/docs\"") && !home.contains("github.com"));
    let (head, guide) = get(addr, "/docs");
    for page in [&home, &guide] {
        let header = page
            .split_once("<header>")
            .unwrap()
            .1
            .split_once("</header>")
            .unwrap()
            .0;
        assert!(header.contains(r#"<bdi>DN7</bdi><span>/</span><b>Distribution</b>"#));
        assert!(header.contains("translate=\"no\""));
        assert!(header.contains("/assets/dn7.svg?v="));
        assert!(!header.contains("data-i18n") && !header.contains("GitHub"));
    }
    assert!(head.starts_with("http/1.1 200 ") && head.contains("text/html"));
    assert!(head.contains("cache-control: no-store") && !head.contains("set-cookie"));
    for path in ["/assets/docs.js", "/assets/docs.css"] {
        assert!(guide.contains(&format!("{path}?v=")));
        let (head, body) = get(addr, path);
        assert!(head.starts_with("http/1.1 200 ") && !body.is_empty());
    }
    for path in [
        "/{project}/latest.json",
        "/{project}/preview.json",
        "/{project}/{version}/manifest.json",
        "/.well-known/dn7-distribution.json",
        "/healthz",
        "/api/v1/versions/{version}/channel",
        "/api/v1/releases",
        "/api/v1/releases/{id}",
        "/api/v1/releases/{id}/publish",
        "/api/v1/releases/{id}/files/{file}",
        "/api/v1/releases/{id}/discard",
    ] {
        assert!(guide.contains(path), "{path}");
    }
    // Navigation and search both use the public HTML, including localized labels.
    for private in [
        "/admin",
        "#admin",
        "#identity",
        "X-DN7-Admin",
        "DN7 ID",
        "后台管理",
        "管理后台",
    ] {
        assert!(
            !guide.contains(private),
            "private console reference in /docs: {private}"
        );
    }
    assert!(guide.contains("DN7_DISTRIBUTION_KEY") && guide.contains("installed_sha256"));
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
    assert!(get(addr, "/admin/").0.starts_with("http/1.1 503 "));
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

#[test]
fn debug_only_accepts_separate_credentials_and_private_https_origins() {
    let site = Site::empty();
    let id = site.0.join("client");
    let secret = site.0.join("secret");
    for (file, value) in [(&id, "dn7_dev_example"), (&secret, &"x".repeat(43)[..])] {
        fs::write(file, value).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    let check = |origin: &str, extra: &str| {
        site.config(&format!("{LOCAL}public_origin='{origin}'\n[dn7_id]\nenvironment='debug'\nclient_id_file='client'\nclient_secret_file='secret'\n{extra}\n"));
        Process::start(site.command("check"))
            .finish()
            .status
            .success()
    };
    for origin in [
        "https://localhost:8443",
        "https://127.0.0.1",
        "https://[::1]:8443",
        "https://[fd00::1]",
        "https://192.168.1.5",
        "https://10.0.0.8",
        "https://172.18.0.9",
    ] {
        assert!(check(origin, ""), "{origin}");
    }
    for origin in [
        "http://localhost",
        "https://dist.dn7.cn",
        "https://public.example",
        "https://localhost.example",
        "https://192.0.2.1",
        "https://[2001:db8::1]",
    ] {
        assert!(!check(origin, ""), "{origin}");
    }
    assert!(!check(
        "https://localhost:8443",
        "event_secret_file='secret'"
    ));
    fs::write(&id, "dn7_production_example").unwrap();
    assert!(!check("https://localhost:8443", ""));
    assert!(!site.0.join("data").exists());
}
