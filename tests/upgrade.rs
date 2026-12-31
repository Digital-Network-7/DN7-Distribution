//! Acceptance tests for the existing distribution-host program. All assertions,
//! fake host state, files and HTTP replies belong to this Rust process.
#![cfg(unix)]
use axum::{
    Router,
    extract::State,
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
};

const NAME: &str = "pre-v1.2.3-20261229T061514Z";
const OTHER: &str = "pre-v1.2.2-20261229T051514Z";
const TAG: &str = "v1.2.3";
const LOCATION: &str = "https://id.dn7.cn/authorize?request=opaque";
const PROGRAM: &str = include_str!("../deploy/finish_upgrade.py");

fn hash() -> String {
    use std::fmt::Write;
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(b"official binary") {
        write!(digest, "{byte:02x}").unwrap();
    }
    digest
}

struct Installation {
    _dir: tempfile::TempDir,
    root: PathBuf,
    folder: PathBuf,
    key: PathBuf,
    live: PathBuf,
    state: Value,
}
impl Installation {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let folder = root.join("rollback").join(NAME);
        let keys = root.join(".config/dn7-dist-backups");
        let key = keys.join(format!("{NAME}.key"));
        let live = root.join("data/signing.key");
        for path in [
            folder.join("conf"),
            root.join("rollback").join(OTHER),
            keys,
            root.join("data"),
            root.join("proc/42"),
        ] {
            fs::create_dir_all(path).unwrap();
        }
        for name in [
            "conf/site.toml",
            "compose.yaml",
            "data.tar.gpg",
            "data.tar.gpg.sha256",
        ] {
            fs::write(folder.join(name), b"backup").unwrap();
        }
        fs::write(&key, b"disposable test key").unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(root.join(".deploy.lock"), b"").unwrap();
        fs::write(&live, b"live").unwrap();
        fs::write(root.join("proc/42/exe"), b"official binary").unwrap();
        let state = json!([{"Id":"original","Image":"image","RestartCount":0,
            "Config":{"Image":format!("dn7-dist:{TAG}")},
            "Mounts":[{"Source":root.join("data"),"Destination":"/data"},{"Source":root.join("conf"),"Destination":"/etc/dn7"}],
            "State":{"Running":true,"Health":{"Status":"healthy"},"Pid":42,"StartedAt":"first"}}]);
        Self {
            _dir: dir,
            root,
            folder,
            key,
            live,
            state,
        }
    }

    async fn run(&self, case: &'static str, name: Option<&str>, ok: bool) -> Vec<String> {
        fs::write(self.root.join("container.json"), self.state.to_string()).unwrap();
        let paths = Arc::new(Mutex::new(Vec::new()));
        let reply = Host {
            paths: paths.clone(),
            root: self.root.clone(),
            case,
        };
        let router = Router::new().fallback(answer).with_state(reply);
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });

        // Redirect only the existing program's environment-dependent I/O.
        // Never contact the real domain, container engine or host filesystem.
        let program = PROGRAM
            .replace(
                "['docker', 'inspect', 'dn7-dist']",
                "['cat', 'container.json']",
            )
            .replace("'/proc/{pid}/exe'", "'proc/{pid}/exe'")
            .replace("Path('/srv/dn7/dist')", "Path.cwd()")
            .replace(
                "http.client.HTTPSConnection('dist.dn7.cn', timeout=10)",
                &format!("http.client.HTTPConnection('{addr}', timeout=10)"),
            );
        for live in [
            "/srv/",
            "/proc/",
            "'docker'",
            "HTTPSConnection",
            "'dist.dn7.cn'",
        ] {
            assert!(!program.contains(live));
        }
        let mut cmd = Command::new("python3");
        cmd.current_dir(&self.root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &self.root)
            .env("TMPDIR", &self.root)
            .args(["-I", "-B", "-c", &program, TAG, &hash(), &"a".repeat(64)]);
        if let Some(name) = name {
            cmd.args(["--backup-id", name]);
        } else {
            cmd.arg("--check-only");
        }
        let out = tokio::task::spawn_blocking(move || cmd.output().unwrap())
            .await
            .unwrap();
        server.abort();
        assert_eq!(
            out.status.success(),
            ok,
            "{case}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!String::from_utf8_lossy(&out.stdout).contains("opaque"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("opaque"));
        assert_eq!(fs::read(&self.live).unwrap(), b"live");
        assert!(self.root.join("rollback").join(OTHER).is_dir());
        let deleted = ok && name.is_some();
        assert_eq!(self.key.exists(), !deleted);
        assert_eq!(self.folder.exists(), !deleted);
        if !deleted {
            assert!(self.folder.join("data.tar.gpg").exists());
        }
        paths.lock().unwrap().clone()
    }
}
#[derive(Clone)]
struct Host {
    root: PathBuf,
    case: &'static str,
    paths: Arc<Mutex<Vec<String>>>,
}

async fn answer(State(host): State<Host>, uri: Uri) -> Response {
    let case = host.case;
    let path = uri.to_string();
    host.paths.lock().unwrap().push(path.clone());
    match path.as_str() {
        "/healthz" if case == "down" => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        "/healthz" => "ok\n".into_response(),
        "/" => "html".into_response(),
        "/admin/" => {
            let status = if case == "unavailable" { 503 } else { 200 };
            let body = if case == "local" {
                "<input type=\"password\">"
            } else {
                r#"<body data-auth="dn7_browser"><script src="https://id.dn7.cn/dn7-id.js"></script><script src="/assets/signin.js?v=123"></script><a href="/admin/oidc/login">Sign in</a></body>"#
            };
            let csp = if case == "blocked" {
                "default-src 'none'"
            } else {
                "frame-src https://id.dn7.cn; frame-ancestors 'none'"
            };
            (
                StatusCode::from_u16(status).unwrap(),
                [
                    (
                        "cache-control",
                        if case == "cacheable" {
                            "public"
                        } else {
                            "no-store"
                        },
                    ),
                    ("content-security-policy", csp),
                ],
                body,
            )
                .into_response()
        }
        "/admin/oidc/login" => {
            let (code, location, cache) = match case {
                "no-fallback" => (503, "", "no-store"),
                "elsewhere" => (
                    303,
                    "https://elsewhere.invalid/authorize?request=t",
                    "no-store",
                ),
                "extra" => (
                    303,
                    "https://id.dn7.cn/authorize?request=t&extra=1",
                    "no-store",
                ),
                "cached-fallback" => (303, LOCATION, "public"),
                _ => (303, LOCATION, "no-store"),
            };
            (
                StatusCode::from_u16(code).unwrap(),
                [("location", location), ("cache-control", cache)],
            )
                .into_response()
        }
        "/.well-known/dn7-distribution.json" => {
            json!({"keys":[{"public_key":if case=="key"{"wrong".into()}else{"a".repeat(64)}}]})
                .to_string()
                .into_response()
        }
        "/dn7-distribution/v1.2.3/manifest.json?os=linux&arch=x86_64" => {
            if case == "replace" {
                let file = host.root.join("container.json");
                let mut state: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
                state[0]["Id"] = json!("replacement");
                fs::write(file, state.to_string()).unwrap();
            }
            json!({"version":TAG,"files":[{"sha256":if case=="sync"{"wrong".into()}else{hash()}}]})
                .to_string()
                .into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[tokio::test]
async fn acceptance_checks_one_sso_hop_and_removes_only_the_named_backup() {
    let site = Installation::new();
    let paths = site.run("ok", None, true).await;
    assert_eq!(paths.iter().filter(|s| s.as_str() == "/admin/").count(), 1);
    assert_eq!(
        paths
            .iter()
            .filter(|s| s.as_str() == "/admin/oidc/login")
            .count(),
        1
    );
    assert_eq!(paths.len(), 6);
    let paths = site.run("ok", Some(NAME), true).await;
    assert_eq!(paths.len(), 12);
}

#[tokio::test]
async fn failed_acceptance_and_interrupted_upgrades_keep_the_backup_key() {
    let mut site = Installation::new();
    for case in [
        "local",
        "unavailable",
        "elsewhere",
        "extra",
        "cacheable",
        "blocked",
        "no-fallback",
        "cached-fallback",
        "down",
        "key",
        "sync",
        "replace",
    ] {
        site.run(case, Some(NAME), false).await;
    }
    for name in [OTHER, &format!("../{NAME}")] {
        site.run("ok", Some(name), false).await;
    }
    let lock = fs::File::open(site.root.join(".deploy.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(site.run("ok", Some(NAME), false).await.is_empty());
    drop(lock);
    site.state[0]["RestartCount"] = json!(1);
    site.run("ok", Some(NAME), false).await;
    site.state[0]["RestartCount"] = json!(0);
    fs::write(site.root.join("proc/42/exe"), b"wrong").unwrap();
    site.run("ok", Some(NAME), false).await;
    fs::write(site.root.join("proc/42/exe"), b"official binary").unwrap();
    fs::write(site.folder.join("extra"), b"").unwrap();
    site.run("ok", Some(NAME), false).await;
    fs::remove_file(site.folder.join("extra")).unwrap();
    fs::set_permissions(&site.folder, fs::Permissions::from_mode(0o500)).unwrap();
    let probe = site.folder.join("probe");
    if fs::write(&probe, b"").is_err() {
        site.run("ok", Some(NAME), false).await;
    } else {
        fs::remove_file(probe).unwrap();
    }
    fs::set_permissions(&site.folder, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&site.key, fs::Permissions::from_mode(0o644)).unwrap();
    site.run("ok", Some(NAME), false).await;
    fs::remove_file(&site.key).unwrap();
    symlink(&site.live, &site.key).unwrap();
    site.run("ok", Some(NAME), false).await;
}
