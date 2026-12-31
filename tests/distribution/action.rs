//! Rust drives the production Action and sync modules in their normal Node
//! runtime. Only synthetic project keys and disposable workspaces are used.
use super::*;
use std::{path::Path, process::Command};
use wire::Server;

const DIST: &str = "https://dist.dn7.cn";
const METADATA: &str =
    "https://api.github.com/repos/Digital-Network-7/DN7-Distribution/releases/tags/";
const ASSET: &str = "https://github.com/Digital-Network-7/DN7-Distribution/releases/download/";
const TAG: &str = "v1.2.3";

struct Job {
    root: PathBuf,
    key: String,
}

impl Job {
    fn new(s: &Console, key: &str) -> Self {
        let root = s.f.dir.path().join("workspace");
        fs::create_dir_all(&root).unwrap();
        Self {
            root,
            key: key.into(),
        }
    }
    fn write(&self, path: &str, data: &str) {
        let dest = self.root.join("dist").join(path);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(dest, data).unwrap();
    }
    fn files(&self) {
        for path in ["linux/app", "windows/app.exe"] {
            self.write(path, path);
        }
    }
    fn command(&self, origin: &str, version: &str, options: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new("node");
        cmd.current_dir(&self.root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("TMPDIR", &self.root)
            .env("GITHUB_WORKSPACE", &self.root)
            .env("INPUT_API-KEY", &self.key)
            .env("INPUT_SERVER", origin)
            .env("INPUT_FILES", "dist/**")
            .env("INPUT_VERSION", version)
            .envs(options.iter().copied());
        cmd
    }
    async fn output(&self, mut cmd: Command, ok: bool) -> String {
        let out = tokio::task::spawn_blocking(move || cmd.output().unwrap())
            .await
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!text.contains(&self.key));
        assert!(!text.contains("github-test"));
        assert_eq!(out.status.success(), ok, "{text}");
        text
    }
    async fn run(
        &self,
        server: &Server,
        version: &str,
        options: &[(&str, &str)],
        ok: bool,
    ) -> String {
        let mut cmd = self.command(&server.origin, version, options);
        cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("action/publish.cjs"))
            .env(
                "NODE_EXTRA_CA_CERTS",
                self.root.parent().unwrap().join("cert.pem"),
            )
            .env("GITHUB_OUTPUT", self.root.join("output"));
        self.output(cmd, ok).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_action_publishes_with_only_a_project_key_over_https() {
    let s = Console::new().await;
    let server = Server::start(&s, true).await;
    let job = Job::new(&s, &s.key);
    let v = "v1";
    assert!(
        job.run(&server, v, &[], false)
            .await
            .contains("No artifacts matched")
    );
    job.files();
    assert!(
        job.run(&server, v, &[("INPUT_SERVER", "http://localhost")], false)
            .await
            .contains("HTTPS")
    );
    job.run(&server, v, &[("INPUT_EXPECTED-PROJECT", "wrong")], false)
        .await;
    let list = s.read("/releases").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["status"], "pending");
    let url = format!("/releases/{}", string(&list[0]["id"]));
    let detail = s.api("GET", &url, Value::Null, 200).await;
    assert!(
        detail["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["ready"] == 0)
    );
    let checks = s.f.id.checks.load(Ordering::SeqCst);
    job.run(&server, v, &[("INPUT_EXPECTED-PROJECT", "xxx")], true)
        .await;
    let trusted = s.metadata("/.well-known/dn7-distribution.json").await;
    let key = string(&trusted["keys"][0]["public_key"]);
    job.run(&server, v, &[("INPUT_PUBLIC-KEY", key)], true)
        .await;
    job.run(&server, v, &[("INPUT_PUBLIC-KEY", &"0".repeat(64))], false)
        .await;
    assert_eq!(checks, s.f.id.checks.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(job.root.join("output")).unwrap(),
        format!("url={}/xxx/v1/\n", server.origin).repeat(2)
    );
    assert_eq!(s.read("/releases").await.as_array().unwrap().len(), 1);
    for file in ["linux/app", "windows/app.exe"] {
        assert_eq!(s.get(&format!("/xxx/v1/{file}"), 200).await.2, file);
    }
    let platform = r#"{"linux/app":{"os":"macos","arch":"aarch64"},"windows/app.exe":{"os":null}}"#;
    for _ in 0..2 {
        job.run(&server, "platforms", &[("INPUT_PLATFORMS", platform)], true)
            .await;
    }
    let doc = s.metadata("/xxx/platforms/manifest.json").await;
    assert_eq!(doc["files"][0]["url"], "/xxx/platforms/linux/app");
    assert_eq!(doc["files"][0]["os"], "macos");
    assert_eq!(doc["files"][0]["arch"], "aarch64");
    assert!(doc["files"][1]["os"].is_null());
    job.write("linux/安装包 +#!%.bin", "special");
    job.run(&server, "v1.0.0+build", &[], true).await;
    assert_eq!(
        s.get(
            "/xxx/v1.0.0%2Bbuild/linux/%E5%AE%89%E8%A3%85%E5%8C%85%20%2B%23%21%25.bin",
            200
        )
        .await
        .2,
        "special"
    );
    fs::remove_file(job.root.join("dist/linux/安装包 +#!%.bin")).unwrap();
    job.write("empty", "");
    job.run(&server, "v-empty", &[("INPUT_CHANNEL", "none")], true)
        .await;
    assert!(
        s.read("/releases")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["version"] == "v-empty" && r["channel"] == "none")
    );
    assert!(s.get("/xxx/v-empty/empty", 200).await.2.is_empty());
    fs::remove_file(job.root.join("dist/empty")).unwrap();
    job.write("windows/app.exe", "changed");
    let replace = [("INPUT_REPLACE-PENDING", "true")];
    job.run(&server, v, &[], false).await;
    job.run(&server, v, &replace, false).await;
    let other = s.issue("xxx", &[]).await;
    for (version, owner, ok) in [
        ("retry", s.key.as_str(), true),
        ("foreign", string(&other["key"]), false),
    ] {
        let old = s
            .as_key(
                owner,
                "POST",
                "/releases",
                manifest(version, &[("app", b"x")]),
                201,
            )
            .await;
        job.run(&server, version, &[], false).await;
        let path = format!("/releases/{}", string(&old["id"]));
        assert_eq!(
            s.as_key(owner, "GET", &path, Value::Null, 200).await["status"],
            "pending"
        );
        job.run(&server, version, &replace, ok).await;
        if !ok {
            assert_eq!(
                s.as_key(owner, "GET", &path, Value::Null, 200).await["status"],
                "pending"
            );
        }
    }
    assert_eq!(s.get("/xxx/retry/windows/app.exe", 200).await.2, "changed");
    s.admin(
        "POST",
        &format!("/keys/{}", s.key_id),
        json!({"action":"revoke"}),
        200,
    )
    .await;
    job.run(&server, "v2", &[], false).await;
    s.get("/xxx/v2/", 404).await;
    assert_eq!(
        s.get("/xxx/v1/windows/app.exe", 200).await.2,
        "windows/app.exe"
    );
    server.stop().await;
}

// Bind the existing modules' request and timer parameters to the Rust fixture.
// The JS runtime only invokes the product. Rust supplies all inputs and checks.
const INVOKE: &str = r#"
const publish=require('./action/publish.cjs'), sync=require('./scripts/sync-release.cjs')
const request=(url,options)=>fetch(process.env.LOOPBACK,{...options,headers:{
  ...options.headers, 'x-target':url, 'x-policy':options.redirect||'default'}, redirect:'error'})
const run=env=>publish(env,request,ms=>console.log('wait',ms))
const done=process.env.RELEASE_TAG ? sync(process.env,request,run) : run(process.env)
done.catch(e=>{console.error(e.message);process.exitCode=1})
"#;

struct Call {
    url: String,
    method: String,
    authenticated: bool,
    policy: String,
    input: Value,
}
struct Bridge {
    s: Arc<Console>,
    calls: Mutex<Vec<Call>>,
    scenario: &'static str,
}

fn github_release(tag: &str, scenario: &str) -> Value {
    let mut assets = Vec::new();
    let mut body = String::new();
    for arch in ["x86_64", "aarch64"] {
        let name = format!("dn7-distribution-{tag}-linux-{arch}");
        let bytes = format!("{name}\0");
        let hash = sha(&bytes);
        body.push_str(&format!("{hash}  {name}\r\n"));
        assets.push(json!({"name":name,"state":"uploaded","size":bytes.len(),
            "browser_download_url":format!("{ASSET}{tag}/{name}"),"digest":format!("sha256:{hash}")}));
    }
    let mut doc = json!({"tag_name":tag,"published_at":"2026-01-01","draft":false,"assets":assets,"body":body});
    match scenario {
        "draft" => doc["draft"] = json!(true),
        "mismatch" => doc["tag_name"] = json!("v9.0.0"),
        "missing" => {
            doc["assets"].as_array_mut().unwrap().pop();
        }
        "duplicate" => {
            let first = doc["assets"][0].clone();
            doc["assets"].as_array_mut().unwrap().push(first);
        }
        "url" => {
            doc["assets"][0]["browser_download_url"] = json!("https://example.invalid/unknown")
        }
        "digest" | "corrupt" => {
            if scenario == "corrupt" {
                doc["body"] = json!("");
            }
            doc["assets"][0]["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        }
        "no-hash" => {
            doc["body"] = json!("");
            doc["assets"][0].as_object_mut().unwrap().remove("digest");
        }
        "size" => doc["assets"][0]["size"] = json!(99),
        "backfill" => {
            doc["assets"][1].as_object_mut().unwrap().remove("digest");
            doc["assets"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"extra"}));
        }
        "prerelease" => {
            doc["prerelease"] = json!(true);
            doc["body"] = Value::Null;
        }
        _ => (),
    }
    doc
}

async fn respond(State(b): State<Arc<Bridge>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let url = parts.headers["x-target"].to_str().unwrap().to_string();
    let policy = parts.headers["x-policy"].to_str().unwrap().to_string();
    let key = parts
        .headers
        .get(header::AUTHORIZATION)
        .map(|v| v.to_str().unwrap());
    let data = to_bytes(body, 2_000_000).await.unwrap();
    let method = parts.method.as_str();
    let n = {
        let mut calls = b.calls.lock().unwrap();
        let n = calls.iter().filter(|c| c.url == url).count();
        calls.push(Call {
            url: url.clone(),
            method: method.into(),
            authenticated: key.is_some(),
            policy,
            input: serde_json::from_slice(&data).unwrap_or(Value::Null),
        });
        n
    };
    let scenario = b.scenario;
    if let Some(tag) = url.strip_prefix(METADATA) {
        if key != Some("Bearer github-test") {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        return Json(github_release(tag, scenario)).into_response();
    }
    if url.starts_with(ASSET) {
        let name = url.rsplit('/').next().unwrap();
        return format!("{name}\0").into_response();
    }
    let Some(path) = url.strip_prefix(DIST) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if scenario == "backoff" {
        let retry = ["", "12", "900", ""][n.min(3)];
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, retry)],
        )
            .into_response();
    }
    if scenario == "prerelease" {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut headers = Vec::new();
    for k in ["content-type", "authorization"] {
        if let Some(h) = parts.headers.get(k) {
            headers.push((k, h.to_str().unwrap()));
        }
    }
    let (status, _, raw) =
        b.s.f
            .raw(method, path, "", &headers, Body::from(data))
            .await;
    if !status.is_success() {
        return (status, raw).into_response();
    }
    if scenario == "lost" && n == 0 {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let mut doc: Value = serde_json::from_slice(&raw).unwrap();
    if method == "GET" {
        match scenario {
            "version" => doc["version"] = json!("v2"),
            "short" => {
                doc["files"].as_array_mut().unwrap().pop();
            }
            "repeated" => doc["files"][1] = doc["files"][0].clone(),
            "wrong-url" => doc["files"][0]["url"] = json!("/other/v1/linux/app"),
            "wrong-size" => doc["files"][0]["bytes"] = json!(500),
            "wrong-hash" => doc["files"][0]["sha256"] = json!("a".repeat(64)),
            "wrong-arch" => doc["files"][0]["arch"] = json!("aarch64"),
            "no-os" => {
                doc["files"][0].as_object_mut().unwrap().remove("os");
            }
            "no-signature" => {
                doc["files"][0].as_object_mut().unwrap().remove("signature");
            }
            "bad-signature" => doc["files"][0]["signature"] = json!("invalid!"),
            "wrong-signature" => {
                doc["files"][1]["signature"] = doc["files"][0]["signature"].clone()
            }
            "old-format" => doc["type"] = json!("manifest"),
            _ => (),
        }
    } else if path == "/api/v1/releases" {
        match scenario {
            "change-platform" => doc["files"][0]["arch"] = json!("riscv64"),
            "drop-os" => {
                doc["files"][0].as_object_mut().unwrap().remove("os");
            }
            "force-os" => doc["files"][0]["os"] = json!("linux"),
            "force-arch" => doc["files"][0]["arch"] = json!("arm"),
            _ => (),
        }
    } else if path.ends_with("/publish") && scenario == "inference" {
        doc["files"][0]["arch"] = json!("arm");
    }
    (status, Json(doc)).into_response()
}

impl Job {
    async fn simulate(
        &self,
        s: &Arc<Console>,
        version: &str,
        scenario: &'static str,
        options: &[(&str, &str)],
        ok: bool,
    ) -> (String, Vec<Call>) {
        let b = Arc::new(Bridge {
            s: s.clone(),
            calls: Mutex::default(),
            scenario,
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = Router::new().fallback(respond).with_state(b.clone());
        let server = MockServer(tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap()
        }));
        let mut cmd = self.command(DIST, version, options);
        cmd.current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("LOOPBACK", format!("http://{address}"))
            .args(["-e", INVOKE]);
        let output = self.output(cmd, ok).await;
        drop(server);
        let calls = std::mem::take(&mut *b.calls.lock().unwrap());
        for call in &calls {
            if call.method == "GET" {
                assert_eq!(call.authenticated, call.url.starts_with(METADATA));
            }
        }
        (output, calls)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn action_retries_recreates_uploads_and_rejects_changed_manifests() {
    let s = Arc::new(Console::new().await);
    let job = Job::new(&s, &s.key);
    job.files();
    let (output, calls) = job.simulate(&s, "backoff", "backoff", &[], false).await;
    assert!(output.contains("HTTP 429"));
    assert_eq!(
        output
            .lines()
            .filter(|s| s.starts_with("wait "))
            .collect::<Vec<_>>(),
        ["wait 5000", "wait 12000", "wait 120000"]
    );
    assert_eq!(calls.len(), 4);
    let (_, calls) = job.simulate(&s, "v1", "lost", &[], true).await;
    assert_eq!(calls.len(), 10);
    assert_eq!(calls.iter().filter(|c| c.method == "PUT").count(), 4);
    assert_eq!(calls.iter().filter(|c| c.method == "GET").count(), 2);
    for (scenario, reason) in [
        ("version", "version mismatch"),
        ("short", "Manifest mismatch"),
        ("repeated", "Manifest mismatch"),
        ("wrong-url", "Manifest mismatch"),
        ("wrong-size", "Manifest mismatch"),
        ("wrong-hash", "Manifest mismatch"),
        ("wrong-arch", "Platform mismatch"),
        ("no-os", "Platform mismatch"),
        ("no-signature", "File signature verification failed"),
        ("bad-signature", "File signature verification failed"),
        ("wrong-signature", "File signature verification failed"),
        ("old-format", "Upgrade the distribution server"),
        ("change-platform", "Platform mismatch"),
    ] {
        let (output, calls) = job.simulate(&s, "v1", scenario, &[], false).await;
        assert!(output.contains(reason), "{scenario}: {output}");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].url, format!("{DIST}/xxx/v1/manifest.json"));
        assert!(!calls[1].authenticated);
    }
    for bad in [
        "{",
        "null",
        "[]",
        r#""linux""#,
        r#"{"dist/linux/app":{"os":"linux"}}"#,
        r#"{"linux/app":null}"#,
        r#"{"linux/app":[]}"#,
        r#"{"linux/app":{"cpu":"arm"}}"#,
        r#"{"linux/app":{"__proto__":null}}"#,
        r#"{"linux/app":{"os":"Linux"}}"#,
        r#"{"linux/app":{"arch":"amd64"}}"#,
        r#"{"linux/app":{"os":false}}"#,
        r#"{"linux/app":{"arch":["arm"]}}"#,
    ] {
        let (output, calls) = job
            .simulate(&s, "bad", "bad", &[("INPUT_PLATFORMS", bad)], false)
            .await;
        assert!(output.contains("Invalid platforms"));
        assert!(calls.is_empty());
    }
    let overrides = r#"{"linux/app":{"os":null,"arch":"aarch64"},"windows/app.exe":{"arch":null}}"#;
    for scenario in ["drop-os", "force-os", "force-arch"] {
        let (output, calls) = job
            .simulate(
                &s,
                scenario,
                scenario,
                &[("INPUT_PLATFORMS", overrides)],
                false,
            )
            .await;
        assert!(output.contains("Platform mismatch"), "{output}");
        assert_eq!(calls.len(), 1);
        let files = &calls[0].input["files"];
        assert_eq!(files[0]["arch"], "aarch64");
        assert_eq!(files[0].get("os"), Some(&Value::Null));
        assert_eq!(files[1].get("arch"), Some(&Value::Null));
        assert!(files[1].get("os").is_none());
    }
    let (output, calls) = job.simulate(&s, "inference", "inference", &[], false).await;
    assert!(output.contains("Platform mismatch"));
    for f in calls[0].input["files"].as_array().unwrap() {
        assert_eq!(f.as_object().unwrap().len(), 3);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn release_sync_mirrors_only_two_verified_originals_without_forwarding_credentials() {
    let s = Arc::new(Console::new().await);
    s.project("dn7-distribution").await;
    let issued = s.issue("dn7-distribution", &[]).await;
    let job = Job::new(&s, string(&issued["key"]));
    let keys = s.metadata("/.well-known/dn7-distribution.json").await;
    let public = string(&keys["keys"][0]["public_key"]);
    let sync = async |scenario: &'static str, ok: bool| {
        let mut options = vec![
            ("GH_TOKEN", "github-test"),
            ("DN7_DISTRIBUTION_KEY", job.key.as_str()),
            ("DN7_PUBLIC_KEY", public),
            ("RELEASE_TAG", TAG),
        ];
        if scenario == "backfill" {
            options.push(("BACKFILL", "true"));
        }
        if scenario == "tag" {
            options.push(("RELEASE_TAG", "../main"));
        }
        if scenario == "key" {
            options.push(("DN7_DISTRIBUTION_KEY", ""));
        }
        let result = job.simulate(&s, "", scenario, &options, ok).await;
        assert_eq!(fs::read_dir(&job.root).unwrap().count(), 0);
        result
    };
    for (scenario, reason) in [
        ("tag", "Invalid release tag"),
        ("key", "Missing GitHub"),
        ("draft", "published release"),
        ("mismatch", "published release"),
        ("missing", "Missing or duplicate"),
        ("duplicate", "Missing or duplicate"),
        ("url", "Unexpected asset URL"),
        ("digest", "digest mismatch"),
        ("no-hash", "Missing release SHA-256"),
        ("corrupt", "verification failed"),
        ("size", "verification failed"),
    ] {
        let (out, calls) = sync(scenario, false).await;
        assert!(out.contains(reason), "{scenario}: {out}");
        assert!(!calls.iter().any(|c| c.url.starts_with(DIST)));
        if matches!(scenario, "tag" | "key") {
            assert!(calls.is_empty());
        }
    }
    let (_, calls) = sync("prerelease", false).await;
    assert_eq!(calls.last().unwrap().input["channel"], "preview");
    let (_, calls) = sync("backfill", true).await;
    let versions: Vec<_> = include_str!("../../.github/distribution-backfill.txt")
        .split_whitespace()
        .collect();
    let posted: Vec<_> = calls
        .iter()
        .filter(|c| c.url == format!("{DIST}/api/v1/releases"))
        .collect();
    assert_eq!(posted.len(), versions.len());
    for (tag, call) in versions.iter().zip(posted) {
        assert_eq!(call.input["version"], *tag);
        assert_eq!(call.input["files"].as_array().unwrap().len(), 2);
        for arch in ["x86_64", "aarch64"] {
            let file = format!("dn7-distribution-{tag}-linux-{arch}");
            let path = format!("/dn7-distribution/{tag}/{file}");
            assert_eq!(s.get(&path, 200).await.2, format!("{file}\0"));
        }
    }
    for c in &calls {
        if c.url.starts_with(METADATA) {
            assert!(c.authenticated);
            assert_eq!(c.policy, "error");
        } else if c.url.starts_with(ASSET) {
            assert!(!c.authenticated);
        } else {
            assert!(c.url.starts_with(DIST));
            assert_eq!(c.policy, "manual");
        }
    }
    sync("published", true).await;
    let (_, retried) = sync("published", true).await;
    let dist: Vec<_> = retried.iter().filter(|c| c.url.starts_with(DIST)).collect();
    assert_eq!(dist.len(), 2);
    assert!(dist[0].authenticated && !dist[1].authenticated);
    assert_eq!(
        dist[1].url,
        format!("{DIST}/dn7-distribution/{TAG}/manifest.json")
    );
}
