use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_release_schema_prunes_expired_digests_and_rejects_obsolete_layouts() {
    use crate::store::Store;
    use rusqlite::Connection;
    let s = Console::new().await;
    assert_eq!(s.count("PRAGMA user_version"), 0);
    assert_eq!(s.count("PRAGMA application_id"), 0x444E3744);
    assert_eq!(
        s.count("SELECT count(*) FROM sqlite_schema WHERE name IN ('admin','sessions')"),
        0
    );
    assert_eq!(
        s.count(concat!(
            "SELECT count(*) FROM distribution_version WHERE version='v",
            env!("CARGO_PKG_VERSION"),
            "'"
        )),
        1
    );
    assert_eq!(s.count("SELECT count(*) FROM pragma_table_info('signing') WHERE name NOT IN ('id','public_key')"),0);
    assert_eq!(s.count("SELECT count(*) FROM pragma_table_info('download_stats') WHERE name IN ('id','started','salt','downloads','unique_ips')"),5);
    assert_eq!(
        s.count("SELECT count(*) FROM pragma_integrity_check WHERE integrity_check='ok'"),
        1
    );
    assert_eq!(s.count("SELECT count(*) FROM pragma_foreign_key_check"), 0);
    let started = s.count("SELECT started FROM download_stats");
    s.sql(
        "INSERT INTO download_ips VALUES(randomblob(32),0);UPDATE download_stats SET unique_ips=1",
    );
    let s = s.restart();
    let overview = s.read("/overview").await;
    assert_eq!(overview["unique_ips"], 1);
    assert_eq!(overview["counting_since"], started);
    assert!(overview.get("project_since").is_none());
    for day in overview["days"].as_array().unwrap() {
        assert_eq!(
            day["downloads"].is_null(),
            day["day"].as_i64().unwrap() < (started + 8 * 3600) / 86400
        );
    }
    assert_eq!(s.count("SELECT count(*) FROM download_ips"), 0);
    assert_eq!(
        s.count("SELECT count(*) FROM pragma_table_info('projects') WHERE name='description'"),
        0
    );
    s.sql("ALTER TABLE projects ADD COLUMN description TEXT NOT NULL DEFAULT ''; INSERT INTO projects(slug,name,description,updated) VALUES ('pkg','Keep','Remove',0)");
    let root = s.data();
    let Fixture { site, dir, .. } = s.f;
    site.close_for_restart();
    assert!(Store::open(&root).is_err());
    assert!(crate::ops::cleanup(&root).is_err());
    let db = Connection::open(root.join("distribution.sqlite3")).unwrap();
    let kept: i64 = db
        .query_row(
            "SELECT count(*) FROM projects WHERE name='Keep' AND description='Remove'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept, 1);
    db.execute_batch("ALTER TABLE projects DROP COLUMN description")
        .unwrap();
    drop(Store::open(&root).unwrap());
    for (app, version) in [(0, 4), (0x444E3744, 5)] {
        db.execute_batch(&format!(
            "PRAGMA application_id={app};PRAGMA user_version={version}"
        ))
        .unwrap();
        assert!(Store::open(&root).is_err());
        assert!(crate::ops::cleanup(&root).is_err());
        for (pragma, n) in [("application_id", app), ("user_version", version)] {
            assert_eq!(
                db.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                n
            );
        }
    }
    drop(db);
    drop(dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_renames_are_recoverable_and_expired_keys_do_not_publish() {
    let s = Console::new().await;
    s.f.call(
        "GET",
        "/admin/api/me",
        &s.cookie,
        &[("origin", "https://other.example")],
        "",
    )
    .await
    .status(403);
    for (action, status) in [("disable", 401), ("enable", 403)] {
        s.admin(
            "POST",
            &format!("/keys/{}", s.key_id),
            json!({"action":action}),
            200,
        )
        .await;
        s.api("GET", "/releases", Value::Null, status).await;
    }
    let content = b"abcdefgh".repeat(131072);
    let files = &[("dir/app", &content[..])];
    let body = manifest("v3", files);
    let reader = s.issue("xxx", &["read"]).await;
    let reader = string(&reader["key"]);
    s.as_key(reader, "POST", "/releases", body.clone(), 403)
        .await;
    let exp = s
        .admin(
            "POST",
            "/keys",
            json!({"project":"xxx","name":"Expires","expires":now()+300}),
            201,
        )
        .await;
    s.sql("UPDATE keys SET expires=1 WHERE name='Expires'");
    s.as_key(string(&exp["key"]), "POST", "/releases", body.clone(), 401)
        .await;
    let huge: Vec<_> = (0..1024)
        .map(|i| json!({"path":i.to_string(),"bytes":64u64*1024*1024*1024,"sha256":sha("a")}))
        .collect();
    s.api(
        "POST",
        "/releases",
        json!({"version":"huge","files":huge}),
        507,
    )
    .await;
    let (a, b) = tokio::join!(
        s.authorized(&s.key, "POST", "/releases", body.clone()),
        s.authorized(&s.key, "POST", "/releases", body)
    );
    assert!(matches!(
        (a.0.as_u16(), b.0.as_u16()),
        (200, 201) | (201, 200)
    ));
    let batch = a.json();
    assert_eq!(batch["id"], b.json()["id"]);
    assert_eq!(
        s.as_key(reader, "GET", "/releases", Value::Null, 200).await,
        json!([])
    );
    let id = string(&batch["id"]);
    s.upload(&s.key, &upload_path(&batch, 0), &content, 200)
        .await;
    let aborted = s.stage(&s.key, manifest("retry", files), files).await;
    s.api("POST", "/releases", manifest("stale", &[("x", b"a")]), 201)
        .await;
    let root = s.data();
    for release in [id, &aborted] {
        fs::rename(
            root.join("staging").join(release),
            root.join("releases").join(release),
        )
        .unwrap();
    }
    let leftover = root.join("releases").join(&aborted);
    let s = s.restart();
    s.api(
        "POST",
        &format!("/releases/{aborted}/discard"),
        json!({}),
        200,
    )
    .await;
    assert!(!leftover.exists());
    let path = "/xxx/v3/dir/app";
    s.get(path, 404).await;
    s.api("POST", &format!("/releases/{id}/publish"), json!({}), 200)
        .await;
    assert_eq!(
        s.as_key(reader, "GET", "/releases", Value::Null, 200).await[0]["status"],
        "published"
    );
    assert_eq!(s.read("/releases").await.as_array().unwrap().len(), 2);
    let (a, b) = tokio::join!(
        s.bytes("GET", path, &[("range", "bytes=0-517")], 206),
        s.bytes("GET", path, &[("range", "bytes=518-")], 206)
    );
    assert_eq!([&a.1[..], &b.1[..]].concat(), content);
    let stats = s.read("/overview").await;
    assert_eq!(stats["downloads"], 1);
    assert_eq!(stats["unique_ips"], 1);
    s.sql("UPDATE releases SET updated=0 WHERE version='stale'");
    fs::create_dir(&leftover).unwrap();
    let s = s.restart();
    crate::ops::cleanup(&root).unwrap();
    assert!(!leftover.exists());
    assert_eq!(s.read("/releases").await.as_array().unwrap().len(), 1);
    s.bytes("HEAD", path, &[], 200).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn staging_is_post_commit_and_reclamation_retries_each_version_independently() {
    let s = Console::new().await;
    let staging = s.data().join("staging");
    let releases = s.data().join("releases");
    let files = &[("file", &b"abc"[..])];
    s.sql("CREATE TRIGGER reject_staged BEFORE INSERT ON events WHEN NEW.action='staged' BEGIN SELECT RAISE(ABORT,'test rollback'); END");
    s.api("POST", "/releases", manifest("rollback", files), 409)
        .await;
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
    s.sql("DROP TRIGGER reject_staged");
    let doc = manifest("retry", files);
    let batch = s.api("POST", "/releases", doc.clone(), 201).await;
    let id = string(&batch["id"]);
    let folder = staging.join(id);
    fs::remove_dir(&folder).unwrap();
    assert_eq!(s.api("POST", "/releases", doc.clone(), 200).await["id"], id);
    assert!(folder.is_dir());
    s.upload(&s.key, &upload_path(&batch, 0), b"abc", 200).await;
    fs::rename(&folder, releases.join(id)).unwrap();
    s.api("POST", "/releases", doc, 200).await;
    assert!(!folder.exists());
    s.api("POST", &format!("/releases/{id}/publish"), json!({}), 200)
        .await;
    let bad = s.publish("one", b"abc").await;
    let good = s.publish("two", b"abc").await;
    let saved = s.data().join("held");
    fs::rename(releases.join(&bad), &saved).unwrap();
    fs::write(releases.join(&bad), b"blocked").unwrap();
    for id in [&bad, &good] {
        s.admin("DELETE", &format!("/releases/{id}"), Value::Null, 200)
            .await;
    }
    crate::quota::reclaim(&s.f.site).unwrap();
    crate::ops::cleanup(&s.data()).unwrap();
    assert!(!releases.join(&good).exists());
    assert_eq!(
        s.count(
            "SELECT purge+ready FROM releases JOIN files ON release=releases.id WHERE version='two'"
        ),
        0
    );
    assert_eq!(
        s.count(
            "SELECT purge+ready FROM releases JOIN files ON release=releases.id WHERE version='one'"
        ),
        2
    );
    fs::remove_file(releases.join(&bad)).unwrap();
    fs::rename(saved, releases.join(&bad)).unwrap();
    crate::quota::reclaim(&s.f.site).unwrap();
    assert!(!releases.join(&bad).exists());
    assert_eq!(
        s.count(
            "SELECT purge+ready FROM releases JOIN files ON release=releases.id WHERE version='one'"
        ),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn range_fallback_block_boundaries_and_removal_without_signer() {
    let s = Console::new().await;
    s.publish("empty", b"").await;
    assert!(
        s.bytes("GET", "/xxx/empty/file", &[("range", "bytes=0-")], 200)
            .await
            .1
            .is_empty()
    );
    s.publish("data", b"abc").await;
    let path = "/xxx/data/file";
    for v in [
        "bytes=0-0,2-2",
        "items=1-",
        "bytes=-0",
        "bytes=2-1",
        "bytes=abc-",
    ] {
        assert_eq!(s.bytes("GET", path, &[("range", v)], 200).await.1, "abc");
    }
    s.bytes("GET", path, &[("range", "bytes=3-")], 416).await;
    assert_eq!(
        s.bytes("GET", path, &[("range", "bytes=1-")], 206).await.1,
        "bc"
    );
    let data = (0..251u8).collect::<Vec<_>>().repeat(601);
    s.publish("blocks", &data).await;
    let before = s.read("/overview").await;
    let path = "/xxx/blocks/file";
    assert_eq!(s.bytes("GET", path, &[], 200).await.1, data);
    let mut expected = data.len();
    for (start, n) in [(7, 32768), (19, 65536), (32763, 65539), (11, 131089)] {
        let range = format!("bytes={start}-{}", start + n - 1);
        assert_eq!(
            s.bytes("GET", path, &[("range", &range)], 206).await.1,
            data[start..start + n]
        );
        expected += n;
    }
    let after = s.read("/overview").await;
    assert_eq!(
        after["traffic"].as_u64().unwrap() - before["traffic"].as_u64().unwrap(),
        expected as u64
    );
    assert_eq!(
        after["downloads"].as_u64().unwrap() - before["downloads"].as_u64().unwrap(),
        1
    );

    s.publish("1.0.0", b"one").await;
    let id = s.publish("2.0.0", b"two").await;
    s.publish("3.0.0-rc1", b"rc").await;
    let old = s.metadata("/xxx/latest.json").await;
    let preview = s.metadata("/xxx/preview.json").await;
    fs::rename(s.data().join("signing.key"), s.data().join("offline")).unwrap();
    s.admin("DELETE", &format!("/releases/{id}"), Value::Null, 200)
        .await;
    s.get("/xxx/2.0.0/file", 410).await;
    assert_eq!(s.metadata("/xxx/preview.json").await, preview);
    let editor = s.issue("xxx", &["classify"]).await;
    let result = s
        .as_key(
            string(&editor["key"]),
            "PUT",
            "/versions/1.0.0/channel",
            json!({"channel":"stable"}),
            200,
        )
        .await;
    assert_eq!(result["changed"], false);
    assert_eq!(result["latest"], "1.0.0");
    assert_eq!(result["preview"], preview["version"]);
    assert_eq!(old["version"], "2.0.0");
    assert_eq!(
        s.metadata("/xxx/latest.json").await,
        s.metadata("/xxx/1.0.0/manifest.json").await
    );
    assert_eq!(
        s.get("/xxx/latest/file", 302).await.location(),
        "/xxx/1.0.0/file"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proxy_changes_are_live_and_never_block_public_downloads() {
    let s = Console::new().await;
    s.publish("v3", b"abcdefghijklmnopqrstuvwxyz").await;
    let route = "/xxx/v3/file";
    let path = "/settings/proxy";
    let status = "/admin/api/settings/proxy/status";
    s.get(status, 401).await;
    s.get(route, 200).await;
    s.trust_loopback().await;
    let inspect = async |source: &str, expected: &str, headers: &[(&str, &str)]| {
        let result = s.f.call("GET", status, &s.cookie, headers, "").await;
        result.status(200);
        assert_eq!(
            result.json(),
            json!({"direct_ip":"127.0.0.1","client_ip":expected,"source":source})
        );
    };
    let local = "127.0.0.1";
    inspect("forwarded", "192.0.2.1", &[("x-real-ip", "192.0.2.1")]).await;
    inspect("forwarded", local, &[("x-real-ip", local)]).await;
    inspect("missing", local, &[]).await;
    inspect("invalid", local, &[("x-real-ip", "not-an-ip")]).await;
    let download = async |ip: &str| {
        let r = s.bytes("GET", route, &[("x-real-ip", ip)], 200).await;
        assert_eq!(r.1, "abcdefghijklmnopqrstuvwxyz");
    };
    tokio::join!(
        download("192.0.2.1"),
        download("192.0.2.1"),
        download("::ffff:192.0.2.1"),
        download("2001:db8::1")
    );
    let stats = s.read("/overview").await;
    assert_eq!(stats["downloads"], 5);
    assert_eq!(stats["unique_ips"], 3);
    for range in ["4-8", "0-4", "0-4", "9-"] {
        s.bytes(
            "GET",
            route,
            &[
                ("x-real-ip", "192.0.2.1"),
                ("range", &format!("bytes={range}")),
            ],
            206,
        )
        .await;
    }
    let stats = s.read("/overview").await;
    assert_eq!(stats["downloads"], 6);
    assert_eq!(stats["unique_ips"], 3);
    for field in ["traffic", "downloads"] {
        let total = stats["project_days"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d[field].as_u64())
            .sum::<u64>();
        assert_eq!(stats[field], total);
    }
    let previous = s.read(path).await;
    assert_eq!(previous["trusted_proxies"], json!([local]));
    let updated = json!({"enabled":true,"trusted_proxies":[local,"192.0.2.0/24","2001:db8::/32"],"real_ip_header":"X-Forwarded-For"});
    for (field, bad) in [
        ("trusted_proxies", json!([])),
        ("trusted_proxies", json!(["0.0.0.0/0"])),
        ("trusted_proxies", json!(["192.0.2.2/24"])),
        ("real_ip_header", json!("invalid header")),
    ] {
        let mut invalid = updated.clone();
        invalid[field] = bad;
        s.admin("PUT", path, invalid, 422).await;
    }
    assert_eq!(s.read(path).await, previous);
    assert_eq!(s.admin("PUT", path, updated.clone(), 200).await, updated);
    let proxy = [("x-forwarded-for", "198.51.100.40, 192.0.2.2, 2001:db8::1")];
    inspect("forwarded", "198.51.100.40", &proxy).await;
    inspect(
        "forwarded",
        "2001:db8:5::10",
        &[("x-forwarded-for", "2001:db8:5::10")],
    )
    .await;
    s.bytes("GET", route, &proxy, 200).await;
    s.bytes("GET", route, &[("x-forwarded-for", "bad value")], 200)
        .await;
    s.get(route, 200).await;
    assert_eq!(s.read("/overview").await["unique_ips"], 4);
    for (field, value, source) in [
        ("trusted_proxies", json!(["192.0.2.0/24"]), "untrusted"),
        ("enabled", json!(false), "disabled"),
    ] {
        let mut config = updated.clone();
        config[field] = value;
        s.admin("PUT", path, config, 200).await;
        inspect(source, local, &proxy).await;
        s.bytes("GET", route, &[("x-forwarded-for", "203.0.113.19")], 200)
            .await;
        assert_eq!(s.read("/overview").await["unique_ips"], 4);
    }
    s.admin("PUT", path, updated.clone(), 200).await;
    let s = s.restart();
    assert_eq!(s.read(path).await, updated);
    assert_eq!(
        s.count("SELECT count(*) FROM download_ips WHERE length(digest)=32"),
        4
    );
    let cfg = s.f.dir.path().join("site.toml");
    let contents = fs::read_to_string(&cfg)
        .unwrap()
        .replace("[server]", "[server]\ntrusted_proxy='192.0.2.55'");
    fs::write(cfg, contents).unwrap();
    let s = s.restart();
    s.get("/healthz", 200).await;
    s.get(route, 200).await;
    s.f.get("/admin/api/me", &s.cookie).await.status(403);
}
