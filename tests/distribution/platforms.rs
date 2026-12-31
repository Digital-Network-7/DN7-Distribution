use super::*;

const LATEST: &str = "/xxx/latest.json";
const PREVIEW: &str = "/xxx/preview.json";
const OLD: &str = "/xxx/v1.2.0/manifest.json";
const QUERY: &str = "?os=linux&arch=aarch64";
const NAME: &str = "bin/app linux-arm64+#";
const RAW: &[u8] = b"test asset";

impl Console {
    pub(super) async fn metadata(&self, path: &str) -> Value {
        self.get(path, 200).await.json()
    }

    async fn package(
        &self,
        version: &str,
        channel: Option<&str>,
        options: &[(&str, Value)],
    ) -> Value {
        let files: Vec<_> = options.iter().map(|(name, _)| (*name, RAW)).collect();
        let mut doc = manifest(version, &files);
        if let Some(channel) = channel {
            doc["channel"] = json!(channel);
        }
        for (i, (_, params)) in options.iter().enumerate() {
            for (k, v) in params.as_object().unwrap() {
                doc["files"][i][k] = v.clone();
            }
        }
        let id = self.stage(&self.key, doc.clone(), &files).await;
        let result = self
            .api("POST", &format!("/releases/{id}/publish"), json!({}), 200)
            .await;
        assert_eq!(self.api("POST", "/releases", doc, 200).await["id"], id);
        result
    }

    async fn compact(&self, endpoint: &str, version: &str, query: &str) -> Value {
        let path = format!("{endpoint}{query}");
        let result = self.metadata(&path).await;
        let encoded = version.replace('+', "%2B");
        let full = self
            .metadata(&format!("/xxx/{encoded}/manifest.json"))
            .await;
        let mut files = Vec::new();
        let filters: Vec<_> =
            url::form_urlencoded::parse(query.trim_start_matches('?').as_bytes()).collect();
        for item in full["files"].as_array().unwrap() {
            assert_eq!(item.as_object().unwrap().len(), 6);
            for k in ["url", "bytes", "sha256", "signature", "os", "arch"] {
                assert!(item.get(k).is_some());
            }
            if !filters.iter().all(|(k, v)| item[k.as_ref()] == v.as_ref()) {
                continue;
            }
            let mut selected = item.clone();
            for (k, _) in &filters {
                selected.as_object_mut().unwrap().remove(k.as_ref());
            }
            assert_eq!(selected["bytes"], RAW.len());
            assert_eq!(selected["sha256"], sha(RAW));
            let url = string(&selected["url"]);
            assert!(url.starts_with(&format!("/xxx/{encoded}/")));
            assert_eq!(self.get(url, 200).await.2.as_bytes(), RAW);
            assert_eq!(
                Base64::decode_vec(string(&selected["signature"]))
                    .unwrap()
                    .len(),
                64
            );
            files.push(selected);
        }
        assert!(!files.is_empty());
        assert_eq!(result, json!({"version":version,"files":files}));
        let prefix = format!(
            "{path}{}installed_sha256=",
            if query.is_empty() { '?' } else { '&' }
        );
        assert_eq!(
            self.metadata(&format!("{prefix}{}", "0".repeat(64))).await,
            result
        );
        let hit = format!("{prefix}{}", sha(RAW));
        let status = if files.len() == 1 { 204 } else { 200 };
        let same = self.get(&hit, status).await;
        if status == 204 {
            assert!(same.2.is_empty());
        } else {
            assert_eq!(same.json(), result);
        }
        assert!(self.bytes("HEAD", &hit, &[], status).await.1.is_empty());
        result
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn platform_fallback_uses_one_matching_file_and_respects_pins_and_metadata() {
    let s = Console::new().await;
    for bad in [json!("bogus"), json!("linux-x64"), json!(42), json!("")] {
        let mut doc = manifest("bad", &[("x", RAW)]);
        doc["files"][0]["os"] = bad;
        s.api("POST", "/releases", doc, 422).await;
    }
    s.package("v1.0.0", None, &[(NAME, json!({}))]).await;
    let old = s
        .package(
            "v1.2.0",
            None,
            &[
                (NAME, json!({})),
                ("portable", json!({"os":"linux","arch":"aarch64"})),
                ("ignore-linux-arm64", json!({"os":null})),
                ("app-windows-arm64", json!({"arch":"x86_64"})),
                ("linux-x64", json!({})),
                ("linux-noarch", json!({"arch":null})),
            ],
        )
        .await;
    let mut indexed = json!({});
    for file in old["files"].as_array().unwrap() {
        indexed[string(&file["path"])] = json!([file["os"], file["arch"]]);
    }
    assert_eq!(
        indexed,
        json!({(NAME):["linux","aarch64"],"portable":["linux","aarch64"],
        "ignore-linux-arm64":[null,"aarch64"],"app-windows-arm64":["windows","x86_64"],
        "linux-x64":["linux","x86_64"],"linux-noarch":["linux",null]})
    );
    s.package("v1.10.0", None, &[("app-win-x64.exe", json!({}))])
        .await;
    s.package(
        "v4.0.0",
        Some("none"),
        &[
            (NAME, json!({})),
            ("manifest.linux.aarch64.json", json!({})),
        ],
    )
    .await;
    s.package("v3.0.0-rc1", None, &[(NAME, json!({}))]).await;
    s.package(
        "v3.1.0-rc1",
        None,
        &[("linux-only", json!({})), ("aarch64-only", json!({}))],
    )
    .await;
    s.admin(
        "PATCH",
        "/settings",
        json!({"card":"api_limits","api_rps":0,"api_ip_rps":20,"api_ip_burst":256}),
        200,
    )
    .await;
    let before = s.f.id.count();
    s.compact(LATEST, "v1.10.0", "").await;
    s.compact(PREVIEW, "v3.1.0-rc1", "").await;
    let full = s.compact(OLD, "v1.2.0", "").await;
    assert_eq!(full["files"][0]["os"], "windows");
    let latest = format!("{LATEST}{QUERY}");
    let fixed = format!("{OLD}{QUERY}");
    let filtered = s.metadata(&latest).await;
    assert_eq!(
        filtered["files"][0]["url"],
        "/xxx/v1.2.0/bin/app%20linux-arm64%2B%23"
    );
    assert_eq!(filtered["files"][1]["url"], "/xxx/v1.2.0/portable");
    s.compact("/xxx/v4.0.0/manifest.json", "v4.0.0", QUERY)
        .await;
    assert_eq!(
        s.metadata("/xxx/latest.json?arch=x86_64&os=windows").await["version"],
        "v1.10.0"
    );
    for (q, preview) in [
        ("?os=linux", "v3.1.0-rc1"),
        ("?arch=aarch64", "v3.1.0-rc1"),
        (QUERY, "v3.0.0-rc1"),
        ("?os=linux&arch=x86_64", "v1.2.0"),
    ] {
        for (endpoint, v) in [(LATEST, "v1.2.0"), (PREVIEW, preview), (OLD, "v1.2.0")] {
            s.compact(endpoint, v, q).await;
        }
    }
    let digest = sha(RAW);
    for endpoint in [LATEST, PREVIEW, OLD] {
        for q in [
            "?os=",
            "?arch=",
            "?os=Linux",
            "?arch=amd64",
            "?os=-",
            "?arch=-",
            "?track=preview",
            "?os=linux&arch=aarch64&unknown=x",
            "?os=linux&os=linux",
            "?arch=arm&arch=x86",
        ] {
            s.get(&format!("{endpoint}{q}"), 422).await;
        }
        for invalid in [
            String::new(),
            digest.to_uppercase(),
            digest[..63].into(),
            format!("{digest}0"),
            "z".repeat(64),
            format!("{digest}&installed_sha256={digest}"),
        ] {
            s.get(&format!("{endpoint}?installed_sha256={invalid}"), 422)
                .await;
        }
        for q in ["?os=macos", "?arch=riscv64", "?os=macos&arch=x86_64"] {
            s.get(&format!("{endpoint}{q}&installed_sha256={digest}"), 404)
                .await;
        }
        for base in [endpoint, endpoint.trim_end_matches(".json")] {
            for query in ["", QUERY] {
                s.get(&format!("{base}.sig{query}"), 404).await;
            }
        }
    }
    for v in ["v1.10.0", "v3.1.0-rc1", "v9.9.9"] {
        s.get(&format!("/xxx/{v}/manifest.json{QUERY}"), 404).await;
    }
    for suffix in ["", ".sig"] {
        s.get(&format!("/api/v1/projects/xxx/resolve{suffix}{QUERY}"), 404)
            .await;
    }
    assert_eq!(s.f.id.count(), before);

    s.pin("latest", Some("v1.10.0"), 200).await;
    for q in [QUERY, "?os=linux", "?arch=aarch64"] {
        s.get(&format!("{LATEST}{q}"), 404).await;
        assert_eq!(s.metadata(&format!("{OLD}{q}")).await["version"], "v1.2.0");
    }
    s.pin("latest", None, 200).await;
    let base = format!("/releases/{}", string(&old["id"]));
    let mut target = String::new();
    for file in old["files"].as_array().unwrap() {
        if file["path"] == NAME || file["path"] == "portable" {
            let url = format!("{base}/files/{}/platform", string(&file["id"]));
            s.admin("PUT", &url, json!({"os":null,"arch":null}), 200)
                .await;
            if file["path"] == NAME {
                target = url;
            }
        }
    }
    assert_eq!(s.metadata(&latest).await["version"], "v1.0.0");
    s.get(&fixed, 404).await;
    let arm = s.metadata("/xxx/latest.json?arch=aarch64").await;
    assert_eq!(arm["files"].as_array().unwrap().len(), 1);
    assert_eq!(arm["files"][0]["url"], "/xxx/v1.2.0/ignore-linux-arm64");
    s.admin("PUT", &target, json!({"os":"invalid"}), 422).await;
    for bad in [
        "[]",
        r#"{"extra":null}"#,
        r#"["linux","aarch64"]"#,
        r#"{"os":"linux","os":"windows"}"#,
    ] {
        s.f.call(
            "PUT",
            &format!("/admin/api{target}"),
            &s.cookie,
            &[("origin", ORIGIN), ("content-type", "application/json")],
            bad,
        )
        .await
        .status(422);
    }
    s.admin("PUT", &target, json!({}), 200).await;
    let after = s.metadata(&latest).await;
    assert_eq!(
        after,
        json!({"version":"v1.2.0","files":[filtered["files"][0]]})
    );
    assert_eq!(s.metadata(&fixed).await, after);
    assert_eq!(s.read(&base).await["updated"], old["updated"]);
    s.admin(
        "PUT",
        &format!("{base}/channel"),
        json!({"channel":"none"}),
        200,
    )
    .await;
    assert_eq!(s.metadata(&latest).await["version"], "v1.0.0");
    assert_eq!(s.metadata(&fixed).await, after);
    s.admin(
        "PUT",
        &format!("{base}/channel"),
        json!({"channel":"stable"}),
        200,
    )
    .await;
    let signing = s.data().join("signing.key");
    let hold = s.data().join("held");
    fs::rename(&signing, &hold).unwrap();
    s.admin("PUT", &target, json!({"os":null}), 200).await;
    assert_eq!(s.metadata(&latest).await["version"], "v1.0.0");
    s.admin("PUT", &target, json!({}), 200).await;
    assert_eq!(s.metadata(&fixed).await, after);
    s.admin("DELETE", &base, Value::Null, 200).await;
    assert_eq!(s.metadata(&latest).await["version"], "v1.0.0");
    for q in ["", "?os=linux", "?arch=aarch64", QUERY] {
        s.get(&format!("{OLD}{q}"), 410).await;
    }
    assert_eq!(s.metadata(LATEST).await["version"], "v1.10.0");
    fs::rename(hold, signing).unwrap();
    let s = s.restart();
    assert_eq!(s.metadata(&latest).await["version"], "v1.0.0");
    s.get(&fixed, 410).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_pin_restores_platform_fallback_and_urls_are_relative() {
    let s = Console::new().await;
    let rc = s
        .publish_as(&s.key, "v1.0.0-rc1", None, &[("win-x64.exe", RAW)])
        .await;
    s.publish_as(&s.key, "v1.5.0", None, &[(NAME, RAW)]).await;
    s.publish_as(&s.key, "v2.0.0", None, &[("win-x64.exe", RAW)])
        .await;
    s.pin("preview", Some("v1.0.0-rc1"), 200).await;
    let preview = format!("{PREVIEW}{QUERY}");
    let fixed = format!("/xxx/v1.5.0/manifest.json{QUERY}");
    s.get(&preview, 404).await;
    s.admin("DELETE", &format!("/releases/{rc}"), Value::Null, 200)
        .await;
    let ident = s.metadata(&preview).await;
    assert_eq!(ident["version"], "v1.5.0");
    assert_eq!(
        ident["files"][0]["url"],
        "/xxx/v1.5.0/bin/app%20linux-arm64%2B%23"
    );
    s.admin(
        "PUT",
        "/projects/xxx",
        json!({"name":"XXX","enabled":false}),
        200,
    )
    .await;
    for url in [&format!("{LATEST}{QUERY}"), &preview, &fixed] {
        s.get(url, 404).await;
    }
    s.admin(
        "PUT",
        "/projects/xxx",
        json!({"name":"XXX","enabled":true}),
        200,
    )
    .await;
    assert_eq!(ident, s.metadata(&preview).await);
    let mut f = s.f;
    for public_origin in ["https://mirror.example", ORIGIN, ""] {
        let mut config = String::from("[server]\nlisten='127.0.0.1:0'\n");
        if !public_origin.is_empty() {
            config.push_str(&format!("public_origin='{public_origin}'\n"));
        }
        fs::write(f.dir.path().join("site.toml"), config).unwrap();
        f = f.reopen();
        for path in [&preview, &fixed] {
            assert_eq!(f.get(path, "").await.json(), ident);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_digest_and_api_replies_are_served_from_the_snapshot() {
    let s = Console::new().await;
    let version = "v1.0.0+build";
    let id = s.publish_as(&s.key, version, None, &[(NAME, RAW)]).await;
    let paths = [LATEST, PREVIEW, "/xxx/v1.0.0%2Bbuild/manifest.json"];
    for endpoint in paths {
        let result = s.compact(endpoint, version, QUERY).await;
        assert_eq!(
            result["files"][0]["url"],
            "/xxx/v1.0.0%2Bbuild/bin/app%20linux-arm64%2B%23"
        );
    }
    s.publish_as(&s.key, "nightly", Some("none"), &[("portable", RAW)])
        .await;
    assert!(
        s.compact("/xxx/nightly/manifest.json", "nightly", "").await["files"][0]["arch"].is_null()
    );
    let s = s.restart();
    let expected = s.metadata(&format!("{LATEST}{QUERY}")).await;
    let digest = string(&expected["files"][0]["sha256"]);
    let files = s.data().join("releases").join(id);
    fs::rename(files, s.data().join("held")).unwrap();
    s.sql("UPDATE projects SET enabled=0;DELETE FROM pointers;UPDATE files SET sha256=lower(hex(zeroblob(32))),signature=zeroblob(64)");
    let requests = s.f.id.count();
    for endpoint in paths {
        let url = format!("{endpoint}{QUERY}");
        assert_eq!(s.metadata(&url).await, expected);
        assert!(
            s.get(&format!("{url}&installed_sha256={digest}"), 204)
                .await
                .2
                .is_empty()
        );
    }
    assert_eq!(s.f.id.count(), requests);
}
