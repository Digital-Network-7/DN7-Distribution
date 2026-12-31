use super::*;

impl Console {
    async fn redirect(&self, name: &str, target: &str, suffix: &str) {
        let path = format!("/xxx/{name}/{suffix}");
        for method in ["GET", "HEAD"] {
            let (headers, _) = self.bytes(method, &path, &[], 302).await;
            assert_eq!(headers[header::LOCATION], format!("/xxx/{target}/{suffix}"));
            assert!(
                headers[header::CACHE_CONTROL]
                    .to_str()
                    .unwrap()
                    .contains("no-store")
            );
        }
    }
    pub(super) async fn pin(&self, name: &str, version: Option<&str>, status: u16) {
        self.admin(
            "PUT",
            &format!("/projects/xxx/pointers/{name}"),
            json!({"version":version}),
            status,
        )
        .await;
    }

    async fn storage(&self, limit: u64, policy: &str, confirm: Option<&Value>, code: u16) -> Value {
        let mut input = json!({"limit_bytes":limit,"policy":policy});
        if let Some(confirm) = confirm {
            input["confirm"] = confirm.clone();
        }
        self.admin("PUT", "/projects/xxx/storage", input, code)
            .await
    }

    async fn apply_limit(&self, limit: u64, policy: &str) {
        let plan = self.storage(limit, policy, None, 200).await;
        self.storage(limit, policy, Some(&plan["confirm"]), 200)
            .await;
    }

    async fn keep(&self, id: &str, keep: bool) {
        self.admin(
            "PUT",
            &format!("/releases/{id}/keep"),
            json!({"keep":keep}),
            200,
        )
        .await;
    }

    async fn change(&self, key: &str, version: &str, channel: &str, code: u16) -> Value {
        self.as_key(
            key,
            "PUT",
            &format!("/versions/{version}/channel"),
            json!({"channel":channel}),
            code,
        )
        .await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn version_channels_and_locked_pointers_redirect_paths_without_caching() {
    let s = Console::new().await;
    let files = &[("beta.zip", &b"abc"[..])];
    let mut bad = manifest("invalid", files);
    bad["channel"] = json!("other");
    s.api("POST", "/releases", bad, 422).await;
    for (i, marker) in [
        "ALPHA", "Beta", "rC", "pre", "preview", "dev", "nightly", "canary", "snapshot",
    ]
    .iter()
    .enumerate()
    {
        let v = format!("test{i}{}{marker}2", ["-", ".", "_", "+"][i % 4]);
        assert_eq!(
            s.api("POST", "/releases", manifest(&v, files), 201).await["channel"],
            "preview"
        );
    }
    for v in [
        "latest",
        "PrEVieW",
        "Latest.json",
        "preview.JSON.sig",
        "PREVIEW.",
        "LATEST.foo.bar",
    ] {
        s.api("POST", "/releases", manifest(v, files), 422).await;
    }
    let stable = s.publish_as(&s.key, "v1.0.0", None, files).await;
    assert_eq!(
        s.read(&format!("/releases/{stable}")).await["channel"],
        "stable"
    );
    assert!(s.get("/xxx/", 200).await.2.contains("stable"));
    for (v, channel) in [
        ("manual-beta", "none"),
        ("manual", "preview"),
        ("force-dev", "stable"),
    ] {
        let mut doc = manifest(v, files);
        doc["channel"] = json!(channel);
        assert_eq!(
            s.api("POST", "/releases", doc, 201).await["channel"],
            channel
        );
    }
    for channel in ["preview", "stable"] {
        s.admin(
            "PUT",
            &format!("/releases/{stable}/channel"),
            json!({"channel":channel}),
            200,
        )
        .await;
        assert_eq!(
            s.read(&format!("/releases/{stable}")).await["channel"],
            channel
        );
    }
    let early = s.publish("v2.0.0-rc.2", b"a").await;
    s.publish("v2.0.0-rc.10", b"b").await;
    s.publish_as(&s.key, "v9.0.0", Some("none"), files).await;
    s.publish("v0.8.7", b"c").await;
    for path in ["", "beta.zip", "manifest.json"] {
        s.redirect("latest", "v1.0.0", path).await;
    }
    for path in ["", "dir/", "linux/x86%2064/%E5%8C%85%23.zip?a=1&b=2"] {
        s.redirect("preview", "v2.0.0-rc.10", path).await;
    }
    s.get("/xxx/latest/%2e%2e/secret", 404).await;
    s.get("/xxx/latest/a%2Fb", 404).await;
    for v in ["v9.0.0", "v2.0.0-rc.2"] {
        s.pin("latest", Some(v), 422).await;
    }
    s.pin("preview", Some("v2.0.0-rc.2"), 200).await;
    s.redirect("preview", "v2.0.0-rc.2", "").await;
    let newer = s.publish("v3.0.0", b"d").await;
    s.redirect("preview", "v3.0.0", "").await;
    assert_eq!(
        s.read("/projects/xxx/pointers").await["preview"]["locked"],
        "v2.0.0-rc.2"
    );
    s.pin("latest", Some("v1.0.0"), 200).await;
    s.redirect("preview", "v2.0.0-rc.2", "").await;
    s.redirect("latest", "v1.0.0", "").await;
    s.pin("latest", None, 200).await;
    s.admin(
        "PUT",
        &format!("/releases/{newer}/channel"),
        json!({"channel":"none"}),
        200,
    )
    .await;
    s.redirect("latest", "v1.0.0", "").await;
    s.redirect("preview", "v2.0.0-rc.2", "").await;
    s.admin("DELETE", &format!("/releases/{early}"), Value::Null, 200)
        .await;
    s.redirect("preview", "v2.0.0-rc.10", "").await;
    s.admin(
        "PUT",
        "/projects/xxx",
        json!({"name":"xxx","enabled":false}),
        200,
    )
    .await;
    s.get("/xxx/latest/", 404).await;
    s.get("/xxx/preview/file", 404).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn classification_key_cannot_publish_or_cross_project_boundaries() {
    let s = Console::new().await;
    s.project("another").await;
    let other = s.issue("another", &[]).await;
    s.publish_as(
        string(&other["key"]),
        "v2.0.0-rc.10",
        None,
        &[("file", b"other")],
    )
    .await;
    s.publish("v0.9.0", b"old").await;
    let id = s
        .publish_as(&s.key, "v1.0.0", Some("preview"), &[("beta.zip", b"abc")])
        .await;
    let path = "/versions/v1.0.0/channel";
    s.change(&s.key, "v1.0.0", "stable", 403).await;
    s.f.call(
        "PUT",
        &format!("/api/v1{path}"),
        &s.cookie,
        &[("content-type", "application/json")],
        r#"{"channel":"stable"}"#,
    )
    .await
    .status(401);
    let grant = s.issue("xxx", &["classify"]).await;
    let key = string(&grant["key"]);
    s.as_key(key, "GET", "/releases", Value::Null, 403).await;
    s.as_key(
        key,
        "POST",
        "/releases",
        manifest("test", &[("x", b"a")]),
        403,
    )
    .await;
    s.change(key, "v1.0.0", "latest", 422).await;
    for input in [
        json!({"channel":"none","project":"another"}),
        json!(["stable"]),
    ] {
        s.as_key(key, "PUT", path, input, 422).await;
    }
    for version in ["1.0.0", "v2.0.0-rc.10"] {
        s.change(key, version, "preview", 404).await;
    }
    let pending = s
        .api(
            "POST",
            "/releases",
            manifest("pending", &[("app", b"a")]),
            201,
        )
        .await;
    s.change(key, "pending", "preview", 409).await;
    assert_eq!(
        s.read(&format!("/releases/{}", string(&pending["id"])))
            .await["channel"],
        "stable"
    );
    let dead = s
        .publish_as(&s.key, "dead", Some("none"), &[("file", b"dead")])
        .await;
    s.admin("DELETE", &format!("/releases/{dead}"), Value::Null, 200)
        .await;
    s.change(key, "dead", "preview", 409).await;
    s.get("/xxx/dead/", 410).await;
    let original = s.get("/xxx/v1.0.0/manifest.json", 200).await.2;
    assert_eq!(
        s.read(&format!("/releases/{id}")).await["channel"],
        "preview"
    );
    let checks = s.f.id.checks.load(Ordering::SeqCst);
    assert_eq!(
        s.change(key, "v1.0.0", "stable", 200).await,
        json!({"ok":true,"version":"v1.0.0","channel":"stable","changed":true,"latest":"v1.0.0","preview":"v1.0.0"})
    );
    assert_eq!(s.get("/xxx/v1.0.0/manifest.json", 200).await.2, original);
    assert_eq!(s.get("/xxx/v1.0.0/beta.zip", 200).await.2, "abc");
    let snapshots = [
        s.get("/xxx/latest.json", 200).await.2,
        s.get("/xxx/preview.json", 200).await.2,
    ];
    assert_eq!(
        s.change(key, "v1.0.0", "stable", 200).await["changed"],
        false
    );
    assert_eq!(
        snapshots,
        [
            s.get("/xxx/latest.json", 200).await.2,
            s.get("/xxx/preview.json", 200).await.2
        ]
    );
    assert_eq!(checks, s.f.id.checks.load(Ordering::SeqCst));
    assert_eq!(s.count("SELECT count(*) FROM events WHERE action='channel_changed' AND subject='xxx/v1.0.0/stable'"),1);
    let audit = s.read("/overview").await;
    let event = audit["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "channel_changed")
        .unwrap();
    assert_eq!(event["actor"], grant["id"]);
    assert_eq!(
        s.change(key, "v1.0.0", "none", 200).await["preview"],
        "v0.9.0"
    );
    let empty = s.change(key, "v0.9.0", "none", 200).await;
    assert!(empty["latest"].is_null() && empty["preview"].is_null());
    s.get("/xxx/latest/", 404).await;
    s.get("/xxx/preview/", 404).await;
    s.change(key, "v0.9.0", "stable", 200).await;
    assert_eq!(
        s.change(key, "v1.0.0", "preview", 200).await["latest"],
        "v0.9.0"
    );
    s.pin("latest", Some("v0.9.0"), 200).await;
    assert_eq!(
        s.change(key, "v1.0.0", "stable", 200).await["latest"],
        "v0.9.0"
    );
    for enabled in [false, true] {
        s.admin(
            "PUT",
            "/projects/xxx",
            json!({"name":"xxx","enabled":enabled}),
            200,
        )
        .await;
        if enabled {
            s.admin(
                "POST",
                &format!("/keys/{}", string(&grant["id"])),
                json!({"action":"revoke"}),
                200,
            )
            .await;
        }
        s.change(key, "v1.0.0", "none", 401).await;
    }
}

fn removal_order(plan: &Value) -> Vec<&str> {
    plan["remove"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| string(&e["version"]))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quota_changes_protect_active_versions_until_the_publication_commits() {
    let s = Console::new().await;
    s.apply_limit(6, "reject").await;
    s.api(
        "POST",
        "/releases",
        manifest("big", &[("file", b"1234567")]),
        413,
    )
    .await;
    s.publish("1.0.0", b"abc").await;
    let files = &[("file", &b"abc"[..])];
    let pending = s.stage(&s.key, manifest("hold", files), files).await;
    assert!(removal_order(&s.storage(2, "reject", None, 200).await).is_empty());
    s.apply_limit(2, "reject").await;
    assert_eq!(s.get("/xxx/1.0.0/file", 200).await.2, "abc");
    s.api(
        "POST",
        &format!("/releases/{pending}/publish"),
        json!({}),
        413,
    )
    .await;
    assert_eq!(
        s.read(&format!("/releases/{pending}")).await["status"],
        "pending"
    );
    s.api("POST", "/releases", manifest("another", files), 413)
        .await;
    s.admin(
        "POST",
        &format!("/releases/{pending}/discard"),
        json!({}),
        200,
    )
    .await;
    s.apply_limit(0, "auto").await;
    let previous = s.publish("1.1.0-beta", b"abc").await;
    let misc = s.publish_as(&s.key, "nightly", Some("none"), files).await;
    s.publish("1.1.0", b"abc").await;
    s.publish("1.2.0-beta", b"abc").await;
    s.publish_as(&s.key, "last", Some("none"), files).await;
    let plan = s.storage(9, "auto", None, 200).await;
    assert_eq!(removal_order(&plan), ["1.1.0-beta", "nightly", "1.0.0"]);
    s.get("/xxx/1.1.0-beta/", 200).await;
    s.keep(&previous, true).await;
    s.storage(9, "auto", Some(&plan["confirm"]), 409).await;
    s.keep(&previous, false).await;
    s.apply_limit(18, "auto").await;
    let upload_files = &[("file", &b"1234"[..])];
    let upload = s
        .stage(&s.key, manifest("2.0.0", upload_files), upload_files)
        .await;
    let publish = format!("/releases/{upload}/publish");
    s.keep(&previous, true).await;
    s.keep(&misc, true).await;
    s.api("POST", "/releases", manifest("too-large", files), 413)
        .await;
    s.api("POST", &publish, json!({}), 413).await;
    s.get("/xxx/1.0.0/", 200).await;
    s.keep(&previous, false).await;
    s.keep(&misc, false).await;
    let key = s.data().join("signing.key");
    let offline = s.data().join("offline");
    fs::rename(&key, &offline).unwrap();
    s.api("POST", &publish, json!({}), 500).await;
    s.get("/xxx/1.1.0-beta/", 200).await;
    s.get("/xxx/nightly/", 200).await;
    fs::rename(offline, key).unwrap();
    s.api("POST", &publish, json!({}), 200).await;
    for version in ["1.1.0-beta", "nightly"] {
        s.get(&format!("/xxx/{version}/file"), 410).await;
        s.api("POST", "/releases", manifest(version, files), 409)
            .await;
    }
    for version in ["1.1.0", "1.2.0-beta", "last"] {
        s.get(&format!("/xxx/{version}/"), 200).await;
    }
    crate::quota::reclaim(&s.f.site).unwrap();
    assert!(!s.data().join("releases").join(&previous).exists());
    assert!(s.count("SELECT count(*) FROM events WHERE action='quota_removed'") >= 2);
    let plan = s.storage(13, "auto", None, 200).await;
    let items = removal_order(&plan);
    assert_eq!(items.len(), 1);
    let path = format!("/xxx/{}/", items[0]);
    s.get(&path, 200).await;
    s.storage(13, "auto", Some(&plan["confirm"]), 200).await;
    s.get(&path, 410).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quota_uses_publication_order_within_each_tier() {
    let s = Console::new().await;
    for (version, channel) in [
        ("4.0.0", "stable"),
        ("3.0.0", "stable"),
        ("6.0.0", "preview"),
        ("2.0.0", "preview"),
        ("z", "none"),
        ("a", "none"),
        ("5.0.0", "stable"),
        ("7.0.0", "preview"),
        ("tail", "none"),
    ] {
        s.publish_as(&s.key, version, Some(channel), &[("file", b"x")])
            .await;
    }
    let order = ["6.0.0", "2.0.0", "z", "a", "4.0.0", "3.0.0"];
    assert_eq!(removal_order(&s.storage(3, "auto", None, 200).await), order);
    s.apply_limit(9, "auto").await;
    s.publish("8.0.0", b"abcdef").await;
    for v in order {
        s.get(&format!("/xxx/{v}/"), 410).await;
    }
    for v in ["tail", "7.0.0", "5.0.0", "8.0.0"] {
        s.get(&format!("/xxx/{v}/"), 200).await;
    }
}
