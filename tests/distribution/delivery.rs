use super::*;
use flate2::read::GzDecoder;
use std::{collections::BTreeSet, io::Read};

#[tokio::test(flavor = "multi_thread")]
async fn public_api_guide_is_available_without_an_identity_provider() {
    let f = Fixture::new().await;
    f.id.down.store(true, Ordering::SeqCst);
    let home = f.get("/", "").await;
    home.status(200);
    assert!(home.2.contains("href=\"/docs\""));
    assert!(!home.2.contains(">GitHub"));
    let docs = f.get("/docs", "").await;
    docs.status(200);
    assert!(
        docs.1[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .contains("text/html")
    );
    assert!(!docs.2.contains("dn7-id.js"));
    assert_eq!(f.id.count(), 0);
    f.get("/docs/", "").await.status(404);
    f.get("/admin/api/projects", "").await.status(401);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn api_guide_manifest_can_be_published_and_queried_under_the_docs_slug() {
    let site = Console::new().await;
    site.project("docs").await;
    let key = site.issue("docs", &["upload", "publish"]).await;
    let key = string(&key["key"]);
    let guide = site.get("/docs", 200).await.2;
    let example = guide
        .split_once("--data '{\n")
        .unwrap()
        .1
        .split_once("\n}'")
        .unwrap()
        .0;
    let batch: Value = serde_json::from_str(&format!("{{{example}}}")).unwrap();
    let id = site
        .stage(key, batch, &[("app-linux-x86_64", b"abc")])
        .await;
    site.as_key(
        key,
        "POST",
        &format!("/releases/{id}/publish"),
        json!({}),
        200,
    )
    .await;
    site.f.id.down.store(true, Ordering::SeqCst);
    let page = site.get("/docs/", 200).await.2;
    assert!(page.contains("/docs/v1.0.0/"));
    let current = site.get("/docs", 200).await.2;
    assert!(current.contains("value=\"docs\"") && current.contains("/docs/latest.json?os=linux"));
    let query = "/docs/latest.json?os=linux&arch=x86_64";
    let response = site.get(query, 200).await.json();
    let file = &response["files"][0];
    assert_eq!(site.get(string(&file["url"]), 200).await.2, "abc");
    site.get(
        &format!("{query}&installed_sha256={}", string(&file["sha256"])),
        204,
    )
    .await;
    assert_eq!(site.get("/docs/", 200).await.2, page);
}

fn assets(html: &str) -> BTreeSet<String> {
    html.split("/assets/")
        .skip(1)
        .map(|tail| {
            let (path, rest) = tail.split_once("?v=").expect("missing asset fingerprint");
            assert!(!path.contains(['"', '<', '>', ' ']));
            assert!(rest[..64].bytes().all(|b| b.is_ascii_hexdigit()));
            format!("/assets/{path}?v={}", &rest[..64])
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn documentation_and_downloads_keep_the_same_navigation_and_site_brand() {
    fn header(html: &str) -> &str {
        html.split_once("<header>")
            .unwrap()
            .1
            .split_once("</header>")
            .unwrap()
            .0
    }
    let site = Console::new().await;
    site.admin(
        "PATCH",
        "/settings",
        json!({
            "card":"site","title":"Example & tools","footer":"Example",
            "logo":"https://example.org/icon.svg"
        }),
        200,
    )
    .await;
    let home = site.get("/", 200).await.2;
    let guide = site.get("/docs", 200).await.2;
    assert!(header(&home).contains("Example &amp; tools"));
    assert!(header(&home).contains("https://example.org/icon.svg"));
    assert!(site.read("/settings").await.get("github").is_none());
    site.admin(
        "PATCH",
        "/settings",
        json!({"card":"site","title":"Changed","footer":"","logo":"","github":"https://example.org"}),
        422,
    )
    .await;
    assert_eq!(header(&home), header(&site.get("/xxx/", 200).await.2));
    let to_docs = r#"href="/docs"><span>API Docs</span>"#;
    let to_downloads = r#"href="/"><span>Downloads</span>"#;
    assert!(header(&home).contains(to_docs));
    assert!(header(&guide).contains(to_downloads));
    assert_eq!(header(&home).replace(to_docs, to_downloads), header(&guide));
    for page in [&home, &guide] {
        let nav = header(page);
        assert_eq!(nav.matches("<a ").count(), 2);
        assert_eq!(nav.matches("#external").count(), 1);
        assert!(!nav.contains("aria-current") && !nav.contains("<select"));
        assert!(!nav.to_lowercase().contains("github"));
    }
    for url in assets(&home).iter().filter(|url| url.contains("download")) {
        assert!(guide.contains(url), "{url}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn assets_have_byte_exact_fingerprints_and_gzip_only_on_explicit_negotiation() {
    let s = Console::new().await;
    let mut refs = assets(&s.get("/", 200).await.2);
    refs.extend(assets(&s.get("/docs", 200).await.2));
    let console = s.f.get("/admin/", &s.cookie).await;
    console.status(200);
    refs.extend(assets(&console.2));
    assert_eq!(refs.len(), 9);
    for url in &refs {
        let (path, digest) = url.split_once("?v=").unwrap();
        let (headers, body) = s.bytes("GET", url, &[], 200).await;
        assert_eq!(sha(&body), digest);
        assert_eq!(
            headers[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert_eq!(headers[header::VARY], "Accept-Encoding");
        assert!(!headers.contains_key(header::CONTENT_ENCODING));
        for encoding in ["gzip", "br, GZip;q=0.8", "*"] {
            let (h, raw) = s
                .bytes("GET", url, &[("accept-encoding", encoding)], 200)
                .await;
            assert_eq!(h[header::CONTENT_ENCODING], "gzip");
            assert_eq!(h[header::VARY], headers[header::VARY]);
            assert_eq!(h[header::CACHE_CONTROL], headers[header::CACHE_CONTROL]);
            let mut clear = Vec::new();
            GzDecoder::new(&raw[..]).read_to_end(&mut clear).unwrap();
            assert_eq!(clear, body);
            assert!(raw.len() < body.len());
            let (head, empty) = s
                .bytes("HEAD", url, &[("accept-encoding", "gzip")], 200)
                .await;
            assert_eq!(head[header::CONTENT_ENCODING], "gzip");
            assert_eq!(head[header::CONTENT_LENGTH], raw.len().to_string());
            assert!(empty.is_empty());
        }
        for encoding in [
            "gzip;q=0, *;q=1",
            "gzip;q=0.000",
            "br",
            "gzip;q=broken",
            "identity;q=1, gzip;q=0.5",
        ] {
            let (h, raw) = s
                .bytes("GET", url, &[("accept-encoding", encoding)], 200)
                .await;
            assert!(!h.contains_key(header::CONTENT_ENCODING));
            assert_eq!(body, raw);
        }
        let (h, _) = s
            .bytes(
                "GET",
                url,
                &[("accept-encoding", "gzip;q=0, identity;q=0")],
                406,
            )
            .await;
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
        assert_eq!(h[header::VARY], "Accept-Encoding");
        for stale in [path, &format!("{path}?v=old"), &format!("{url}&extra=1")] {
            let (h, raw) = s.bytes("GET", stale, &[], 200).await;
            assert_eq!(h[header::CACHE_CONTROL], "no-store");
            assert_eq!(body, raw);
        }
        if path.ends_with("admin.js") {
            assert!(assets(std::str::from_utf8(&body).unwrap()).is_subset(&refs));
        }
    }
    s.publish("v1.0.0", b"123").await;
    for (path, status) in [
        ("/", 200),
        ("/docs", 200),
        ("/xxx/", 200),
        ("/admin/", 200),
        ("/xxx/v1.0.0/", 200),
        ("/xxx/latest.json", 200),
        ("/xxx/latest/", 302),
        ("/xxx/v1.0.0/file", 200),
        ("/assets/unknown.js", 404),
    ] {
        let cookie = if path == "/admin/" { &s.cookie } else { "" };
        let r =
            s.f.call("GET", path, cookie, &[("accept-encoding", "gzip")], "")
                .await;
        r.status(status);
        assert_eq!(r.1[header::CACHE_CONTROL], "no-store");
        assert!(!r.1.contains_key(header::CONTENT_ENCODING));
        if path.ends_with('/') && status == 200 {
            assert!(assets(&r.2).is_subset(&refs));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_filtering_only_exposes_pending_releases_to_their_owner_or_admin() {
    let s = Console::new().await;
    let reader = s.issue("xxx", &["read"]).await;
    let reader = string(&reader["key"]);
    s.project("other").await;
    let other = s.issue("other", &[]).await;
    s.publish("v1.0.0", b"data").await;
    s.publish_as(string(&other["key"]), "v2.0.0", None, &[("other", b"data")])
        .await;
    s.api(
        "POST",
        "/releases",
        manifest("v1.1.0", &[("pending", b"data")]),
        201,
    )
    .await;
    let all = s.read("/releases").await;
    let rows = all.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for slug in ["xxx", "other", "missing"] {
        let expected: Vec<_> = rows.iter().filter(|row| row["project"] == slug).collect();
        assert_eq!(
            s.read(&format!("/releases?project={slug}")).await,
            json!(expected)
        );
    }
    let read = s
        .as_key(reader, "GET", "/releases?project=xxx", Value::Null, 200)
        .await;
    assert_eq!(read.as_array().unwrap().len(), 1);
    assert_eq!(read[0]["version"], "v1.0.0");
    s.as_key(reader, "GET", "/releases?project=other", Value::Null, 403)
        .await;
    s.api("GET", "/releases?project=xxx", Value::Null, 403)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn directory_refresh_cannot_resurrect_a_release_during_an_unrelated_save() {
    let s = Console::new().await;
    assert!(s.get("/", 200).await.2.contains("/xxx/"));
    assert!(s.get("/xxx/", 200).await.2.contains("No files"));
    let id = s.publish("v1.0.0", b"data").await;
    assert!(s.get("/xxx/", 200).await.2.contains("v1.0.0"));
    s.admin(
        "PATCH",
        "/settings",
        json!({"card":"site","title":"Example & Demo","footer":"Changed","logo":""}),
        200,
    )
    .await;
    for path in ["/", "/xxx/", "/xxx/v1.0.0/"] {
        assert!(s.get(path, 200).await.2.contains("Example &amp; Demo"));
    }
    let save = async {
        for n in 50..55 {
            s.admin(
                "PATCH",
                "/settings",
                json!({"card":"api_limits","api_rps":0,"api_ip_rps":100,"api_ip_burst":n}),
                200,
            )
            .await;
        }
    };
    let path = format!("/releases/{id}");
    tokio::join!(save, s.admin("DELETE", &path, Value::Null, 200));
    assert!(!s.get("/xxx/", 200).await.2.contains("v1.0.0"));
    assert_eq!(s.read("/settings").await["api_ip_burst"], 54);
    s.get("/xxx/latest.json", 404).await;
    s.get("/xxx/v1.0.0/", 410).await;
    s.admin(
        "PUT",
        "/projects/xxx",
        json!({"name":"Demo","enabled":false}),
        200,
    )
    .await;
    s.get("/xxx/", 404).await;
    let empty = s.get("/", 200).await;
    assert!(!empty.2.contains("/xxx/") && empty.2.contains("No projects"));
}
