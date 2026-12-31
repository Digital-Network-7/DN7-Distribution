use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_batches_are_owned_retryable_and_atomic() {
    let s = Console::new().await;
    s.project("yyy").await;
    let sibling = s.issue("yyy", &[]).await;
    let other = s
        .issue("xxx", &["read", "upload", "publish", "delete"])
        .await;
    let other = string(&other["key"]);
    assert!(!s.read("/keys").await.to_string().contains(&s.key));
    s.get("/api/v1/releases", 401).await;
    s.api("GET", "/releases", Value::Null, 403).await;
    let old = s
        .api(
            "POST",
            "/releases",
            manifest("retry", &[("app", b"old")]),
            201,
        )
        .await;
    let base = format!("/releases/{}", string(&old["id"]));
    let changed = manifest("retry", &[("app", b"new")]);
    assert_eq!(
        s.api("POST", "/releases", changed.clone(), 409).await,
        json!({"error":"pending_manifest_conflict","pending_id":old["id"]})
    );
    assert!(
        s.as_key(other, "POST", "/releases", changed.clone(), 409)
            .await
            .get("pending_id")
            .is_none()
    );
    for (key, status) in [(other, 403), (string(&sibling["key"]), 404)] {
        s.as_key(key, "POST", &format!("{base}/discard"), json!({}), status)
            .await;
    }
    s.admin("DELETE", &base, Value::Null, 409).await;
    let upload = upload_path(&old, 0);
    s.upload(&s.key, &upload, b"old", 200).await;
    s.api("POST", &format!("{base}/discard"), json!({}), 200)
        .await;
    assert!(!s.data().join("staging").join(string(&old["id"])).exists());
    let fresh = s.api("POST", "/releases", changed.clone(), 201).await;
    assert_ne!(fresh["id"], old["id"]);
    assert_eq!(fresh["files"][0]["ready"], 0);
    s.upload(&s.key, &upload, b"old", 404).await;
    for action in ["publish", "discard"] {
        s.api("POST", &format!("{base}/{action}"), json!({}), 404)
            .await;
    }
    assert_eq!(
        s.api("POST", "/releases", changed, 200).await["id"],
        fresh["id"]
    );
    s.api(
        "POST",
        &format!("/releases/{}/discard", string(&fresh["id"])),
        json!({}),
        200,
    )
    .await;

    let files = &[("app", &b"payload"[..])];
    let id = s.stage(other, manifest("race", files), files).await;
    let publish = format!("/releases/{id}/publish");
    let discard = format!("/releases/{id}/discard");
    let (published, discarded) = tokio::join!(
        s.authorized(other, "POST", &publish, json!({})),
        s.authorized(other, "POST", &discard, json!({}))
    );
    match (published.0.as_u16(), discarded.0.as_u16()) {
        (200, 409) => {
            assert_eq!(s.get("/xxx/race/app", 200).await.2, "payload");
            s.as_key(
                other,
                "DELETE",
                &format!("/releases/{id}"),
                Value::Null,
                200,
            )
            .await;
        }
        (404, 200) => {
            s.get("/xxx/race/app", 404).await;
            s.as_key(other, "POST", "/releases", manifest("race", files), 201)
                .await;
        }
        other => panic!("unexpected publish/discard outcome {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_visibility_and_download_meter_survive_restart() {
    let s = Console::new().await;
    s.project("yyy").await;
    for (slug, status) in [("xxx", 409), ("admin", 422)] {
        s.admin(
            "POST",
            "/projects",
            json!({"slug":slug,"name":"Other"}),
            status,
        )
        .await;
    }
    assert!(s.get("/", 200).await.2.contains("XXX"));
    s.sql("UPDATE projects SET name='db-only' WHERE slug='xxx'");
    assert!(!s.get("/", 200).await.2.contains("db-only"));
    s.admin(
        "PUT",
        "/projects/xxx",
        json!({"name":"Refreshed","enabled":true}),
        200,
    )
    .await;
    assert!(s.get("/", 200).await.2.contains("Refreshed"));
    let sibling = s.issue("yyy", &[]).await;
    let files = &[
        ("linux/app", &b"abcdef"[..]),
        ("win/app.exe", &b"98765"[..]),
    ];
    s.api(
        "POST",
        "/releases",
        manifest("bad", &[("../outside", b"a")]),
        422,
    )
    .await;
    let doc = manifest("v1.0", files);
    let batch = s.api("POST", "/releases", doc.clone(), 201).await;
    let id = string(&batch["id"]);
    let base = format!("/releases/{id}");
    assert_eq!(s.api("POST", "/releases", doc.clone(), 200).await["id"], id);
    s.api("POST", "/releases", manifest("v1.0", &[("x", b"a")]), 409)
        .await;
    s.as_key(string(&sibling["key"]), "GET", &base, Value::Null, 404)
        .await;
    let publish = format!("{base}/publish");
    let checks = s.f.id.checks.load(Ordering::SeqCst);
    for (i, file) in batch["files"].as_array().unwrap().iter().enumerate() {
        let url = upload_path(&batch, i);
        s.upload(&s.key, &url, b"bad", 422).await;
        let data = files
            .iter()
            .find(|(name, _)| file["path"] == *name)
            .unwrap()
            .1;
        s.upload(&s.key, &url, data, 200).await;
        if i == 0 {
            s.api("POST", &publish, json!({}), 409).await;
            s.get("/xxx/v1.0/linux/app", 404).await;
            assert!(!s.get("/xxx/", 200).await.2.contains("v1.0"));
        }
    }
    let (a, b) = tokio::join!(
        s.api("POST", &publish, json!({}), 200),
        s.api("POST", &publish, json!({}), 200)
    );
    assert_eq!(a["url"], "/xxx/v1.0/");
    assert_eq!(a["url"], b["url"]);
    let url = "/xxx/v1.0/linux/app";
    assert_eq!(s.get(url, 200).await.2, "abcdef");
    assert_eq!(
        s.bytes("GET", url, &[("range", "bytes=1-3")], 206).await.1,
        "bcd"
    );
    s.bytes("GET", url, &[("range", "bytes=9-")], 416).await;
    s.bytes("HEAD", url, &[], 200).await;
    assert_eq!(checks, s.f.id.checks.load(Ordering::SeqCst));
    let stats = s.read("/overview").await;
    assert_eq!(stats["downloads"], 1);
    assert_eq!(stats["unique_ips"], 1);
    assert_eq!(stats["traffic"], 9);
    assert_eq!(stats["project_days"][0]["project"], "xxx");
    assert_eq!(stats["project_days"][0]["traffic"], 9);
    for project in s.read("/projects").await.as_array().unwrap() {
        assert_eq!(project["downloads"], u64::from(project["slug"] == "xxx"));
    }
    s.api("POST", &format!("{base}/discard"), json!({}), 409)
        .await;
    s.admin("POST", &format!("{base}/discard"), json!({}), 409)
        .await;
    s.api("DELETE", &base, Value::Null, 403).await;
    let pending = s
        .api("POST", "/releases", manifest("v2", &[("a", b"a")]), 201)
        .await;
    s.admin(
        "POST",
        &format!("/keys/{}", s.key_id),
        json!({"action":"revoke"}),
        200,
    )
    .await;
    for action in ["publish", "discard"] {
        s.api(
            "POST",
            &format!("/releases/{}/{action}", string(&pending["id"])),
            json!({}),
            401,
        )
        .await;
    }
    for enabled in [false, true] {
        s.admin(
            "PUT",
            "/projects/xxx",
            json!({"name":"XXX","enabled":enabled}),
            200,
        )
        .await;
        s.get(url, if enabled { 200 } else { 404 }).await;
        if !enabled {
            s.admin(
                "POST",
                &format!("/releases/{}/discard", string(&pending["id"])),
                json!({}),
                200,
            )
            .await;
        }
    }
    let s = s.restart();
    assert_eq!(s.get(url, 200).await.2, "abcdef");
    let o = s.read("/overview").await;
    assert_eq!(o["downloads"], 3);
    assert_eq!(o["traffic"], 21);
    assert_eq!(o["unique_ips"], 1);
    let days = o["days"].as_array().unwrap();
    assert_eq!(days.len(), 30);
    assert!(days[0]["downloads"].is_null());
    assert_eq!(
        days.iter()
            .filter_map(|d| d["downloads"].as_u64())
            .sum::<u64>(),
        3
    );
    assert!(
        days.iter()
            .all(|d| d["unique_ips"].as_u64().unwrap_or(0) <= 1)
    );
    let s = s.restart();
    assert_eq!(s.get("/xxx/v1.0/win/app.exe", 200).await.2, "98765");
    s.admin("DELETE", &base, Value::Null, 200).await;
    s.admin("POST", &format!("{base}/discard"), json!({}), 409)
        .await;
    s.get(url, 410).await;
    let o = s.read("/overview").await;
    assert_eq!(o["files"], 0);
    assert_eq!(o["downloads"], 4);
    assert_eq!(o["traffic"], 26);
    assert_eq!(
        o["project_days"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["traffic"].as_u64())
            .sum::<u64>(),
        26
    );
    crate::quota::reclaim(&s.f.site).unwrap();
    crate::ops::cleanup(&s.data()).unwrap();
    assert!(!s.data().join("releases").join(id).exists());
    let mut doc = doc;
    doc["project"] = json!("xxx");
    s.admin("POST", "/releases", doc, 409).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_deletion_is_confirmed_audited_and_safe_to_retry() {
    let s = Console::new().await;
    let target = "/projects/xxx";
    s.admin(
        "POST",
        "/projects",
        json!({"slug":"old","name":"测试包","description":"old"}),
        422,
    )
    .await;
    s.admin(
        "PUT",
        target,
        json!({"name":"旧请求","enabled":true,"description":"old"}),
        422,
    )
    .await;
    let project = &s.read("/projects").await[0];
    assert!(project.get("description").is_none());
    assert!(project["created_id"].as_i64().unwrap() > 0);
    let confirm = json!({"confirm":"xxx","created_id":project["created_id"]});
    s.project("xxx-docs").await;
    let other = s.issue("xxx-docs", &["read", "upload", "publish"]).await;
    let other = string(&other["key"]);
    let key = s
        .issue("xxx", &["read", "upload", "publish", "delete"])
        .await;
    let key = string(&key["key"]);
    s.admin(
        "POST",
        &format!("/keys/{}", s.key_id),
        json!({"action":"revoke"}),
        200,
    )
    .await;
    let live = s.publish_as(key, "v1.0.0", None, &[("app", b"old")]).await;
    let draft = &[("app", &b"draft"[..])];
    let pending = s.stage(key, manifest("v2.0.0", draft), draft).await;
    let removed = s.publish_as(key, "v0.9.0", None, &[("app", b"gone")]).await;
    s.as_key(
        key,
        "DELETE",
        &format!("/releases/{removed}"),
        Value::Null,
        200,
    )
    .await;
    s.admin(
        "PUT",
        "/projects/xxx/pointers/latest",
        json!({"version":"v1.0.0"}),
        200,
    )
    .await;
    let sibling = s
        .publish_as(other, "v1.0.0", None, &[("app", b"docs")])
        .await;
    assert_eq!(s.get("/xxx-docs/v1.0.0/app", 200).await.2, "docs");
    assert_eq!(s.get("/xxx/v1.0.0/app", 200).await.2, "old");
    assert_eq!(
        s.read("/overview").await["project_days"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for auth in [String::new(), format!("Bearer {key}")] {
        s.f.call(
            "DELETE",
            "/admin/api/projects/xxx",
            "",
            &[
                ("authorization", &auth),
                ("content-type", "application/json"),
            ],
            &confirm.to_string(),
        )
        .await
        .status(401);
    }
    for body in [
        Value::Null,
        json!({}),
        json!({"confirm":"xxx"}),
        json!({"confirm":"xxx-docs","created_id":project["created_id"]}),
    ] {
        s.admin("DELETE", target, body, 422).await;
    }
    let items = s.as_key(key, "GET", "/releases", Value::Null, 200).await;
    for (id, status) in [
        (&live, "published"),
        (&pending, "pending"),
        (&removed, "removed"),
    ] {
        assert!(
            items
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == id.as_str() && r["status"] == status)
        );
    }
    assert!(s.data().join("releases").join(&live).is_dir());
    assert!(s.data().join("staging").join(&pending).is_dir());
    s.get("/xxx/v0.9.0/app", 410).await;
    s.get("/xxx/latest/app", 302).await;
    for url in ["v1.0.0/manifest.json", "latest.json", "preview.json"] {
        s.get(&format!("/xxx/{url}"), 200).await;
    }
    s.get("/xxx/v1.0.0/app", 200).await;
    s.sql("CREATE TRIGGER cancel_delete BEFORE INSERT ON events WHEN new.action='project_deleted' BEGIN SELECT raise(ABORT,'rollback'); END");
    s.admin("DELETE", target, confirm.clone(), 409).await;
    assert_eq!(
        s.count("SELECT count(*) FROM events WHERE action='project_purge'"),
        0
    );
    s.sql("DROP TRIGGER cancel_delete");
    assert_eq!(
        s.as_key(key, "GET", &format!("/releases/{live}"), Value::Null, 200)
            .await["status"],
        "published"
    );
    assert_eq!(
        s.get("/xxx/latest.json", 200).await.json()["version"],
        "v1.0.0"
    );
    assert_eq!(
        s.admin("DELETE", target, confirm.clone(), 200).await,
        json!({"ok":true})
    );
    s.admin("DELETE", target, confirm.clone(), 404).await;
    for path in [
        "",
        "v1.0.0/",
        "v1.0.0/app",
        "v0.9.0/app",
        "latest/app",
        "v1.0.0/manifest.json",
        "latest.json",
        "preview.json",
    ] {
        s.get(&format!("/xxx/{path}"), 404).await;
    }
    s.as_key(key, "GET", "/releases", Value::Null, 401).await;
    let stats = s.read("/overview").await;
    assert_eq!(stats["downloads"], 3);
    assert_eq!(stats["unique_ips"], 1);
    assert_eq!(stats["traffic"], 10);
    let days = stats["project_days"].as_array().unwrap();
    assert_eq!(days.len(), 1);
    assert_eq!(days[0]["project"], "xxx-docs");
    assert_eq!(days[0]["traffic"], 4);
    let events = stats["events"].as_array().unwrap();
    let deletion = events
        .iter()
        .find(|e| e["action"] == "project_deleted")
        .unwrap();
    assert_eq!(deletion["actor"], format!("dn7_id:{SUB}"));
    assert_eq!(deletion["subject"], "xxx");
    assert_eq!(s.count("SELECT count(*) FROM projects"), 1);
    for table in ["keys", "project_days", "releases", "pointers"] {
        assert_eq!(
            s.count(&format!("SELECT count(*) FROM {table} WHERE project='xxx'")),
            0
        );
    }
    assert_eq!(s.count("SELECT count(*) FROM files"), 1);
    assert_eq!(s.count("SELECT count(*) FROM pragma_foreign_key_check"), 0);
    let s = s.restart();
    crate::quota::reclaim(&s.f.site).unwrap();
    for dir in ["releases", "staging"] {
        for id in [&live, &pending, &removed] {
            assert!(!s.data().join(dir).join(id).exists());
        }
    }
    assert_eq!(
        s.as_key(
            other,
            "GET",
            &format!("/releases/{sibling}"),
            Value::Null,
            200
        )
        .await["status"],
        "published"
    );
    assert_eq!(
        s.get("/xxx-docs/latest.json", 200).await.json()["version"],
        "v1.0.0"
    );
    assert_eq!(s.get("/xxx-docs/v1.0.0/app", 200).await.2, "docs");
    s.project("xxx").await;
    for row in s.read("/projects").await.as_array().unwrap() {
        assert_eq!(row["downloads"], if row["slug"] == "xxx" { 0 } else { 2 });
    }
    s.as_key(key, "GET", "/releases", Value::Null, 401).await;
    let replacement = s.issue("xxx", &[]).await;
    assert_ne!(
        s.publish_as(
            string(&replacement["key"]),
            "v1.0.0",
            None,
            &[("app", b"new")]
        )
        .await,
        live
    );
    s.admin("DELETE", target, confirm, 409).await;
    assert_eq!(s.get("/xxx/v1.0.0/app", 200).await.2, "new");
}
