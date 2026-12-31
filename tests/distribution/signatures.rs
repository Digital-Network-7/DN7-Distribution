use super::*;
use crate::verify_platform::verify_mirror;

const VERSION: &str = "1.0.0+1";
const FIXED: &str = "/xxx/1.0.0%2B1/manifest.json";
const FILE: &str = "dir/a +#";
const LATEST: &str = "/xxx/latest.json";
const PUB: &str = "/.well-known/dn7-distribution.json";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_files_verify_from_any_of_the_three_replies_without_a_live_signer() {
    let s = Console::new().await;
    let keyfile = s.data().join("signing.key");
    let hold = s.data().join("hold");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&keyfile).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    for name in ["manifest.json", "manifest.json/child"] {
        let mut bad = manifest("conflict", &[(name, b"a")]);
        bad["project"] = json!("xxx");
        s.admin("POST", "/releases", bad, 422).await;
    }
    let mut doc = manifest(VERSION, &[(FILE, b"abc")]);
    doc["project"] = json!("xxx");
    let batch = s.admin("POST", "/releases", doc, 201).await;
    let release = format!("/releases/{}", string(&batch["id"]));
    let upload = format!("{release}/files/{}", string(&batch["files"][0]["id"]));
    s.f.call(
        "PUT",
        &format!("/admin/api{upload}"),
        &s.cookie,
        &[
            ("origin", ORIGIN),
            ("content-type", "application/octet-stream"),
        ],
        "abc",
    )
    .await
    .status(200);
    fs::rename(&keyfile, &hold).unwrap();
    s.admin("POST", &format!("{release}/publish"), json!({}), 500)
        .await;
    s.get(FIXED, 404).await;
    assert_eq!(s.read(&release).await["status"], "pending");
    fs::rename(&hold, &keyfile).unwrap();
    s.admin("POST", &format!("{release}/publish"), json!({}), 200)
        .await;
    let first = s.metadata(LATEST).await;
    assert_eq!(first["version"], VERSION);
    assert_eq!(first, s.metadata(FIXED).await);
    assert_eq!(first, s.metadata("/xxx/preview.json").await);
    let item = &first["files"][0];
    assert_eq!(item["url"], "/xxx/1.0.0%2B1/dir/a%20%2B%23");
    assert_eq!(s.get(string(&item["url"]), 200).await.2, "abc");
    assert_eq!(item["sha256"], sha("abc"));
    let keys = s.metadata(PUB).await;
    assert_eq!(keys.as_object().unwrap().len(), 2);
    assert_eq!(keys["format"], 1);
    assert_eq!(keys["keys"].as_array().unwrap().len(), 1);
    let editor = s.issue("xxx", &["classify"]).await;
    fs::rename(&keyfile, &hold).unwrap();
    s.admin(
        "PUT",
        &format!("{release}/channel"),
        json!({"channel":"preview"}),
        200,
    )
    .await;
    s.get(LATEST, 404).await;
    assert_eq!(s.metadata("/xxx/preview.json").await, first);
    assert_eq!(
        s.as_key(
            string(&editor["key"]),
            "PUT",
            "/versions/1.0.0%2B1/channel",
            json!({"channel":"stable"}),
            200
        )
        .await["latest"],
        VERSION
    );
    s.admin(
        "PUT",
        &format!("{upload}/platform"),
        json!({"os":"linux","arch":"aarch64"}),
        200,
    )
    .await;
    s.pin("latest", Some(VERSION), 200).await;
    let current = s.metadata(LATEST).await;
    assert_eq!(current["files"][0]["signature"], item["signature"]);
    fs::rename(hold, keyfile).unwrap();
    let s = s.restart();
    assert_eq!(s.metadata(LATEST).await, current);
    assert_eq!(s.metadata(PUB).await, keys);

    let root = s.f.dir.path().join("mirror");
    let project = root.join("xxx");
    let artifact = project.join(VERSION).join(FILE);
    let trusted = root.join("keys.json");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::write(&artifact, b"abc").unwrap();
    fs::write(&trusted, keys.to_string()).unwrap();
    let verify = |target, platform| verify_mirror(&root, &trusted, "xxx", target, platform);
    for (target, url) in [
        ("latest", LATEST),
        ("preview", "/xxx/preview.json"),
        (VERSION, FIXED),
    ] {
        let path = if target == VERSION {
            project.join(VERSION).join("manifest.json")
        } else {
            project.join(format!("{target}.json"))
        };
        fs::write(&path, s.get(url, 200).await.2).unwrap();
        verify(target, None).unwrap();
        fs::remove_file(path).unwrap();
        let stem = if target == VERSION {
            format!("manifest@{VERSION}")
        } else {
            target.to_owned()
        };
        for (os, arch, query) in [
            ("linux", "-", "os=linux"),
            ("-", "aarch64", "arch=aarch64"),
            ("linux", "aarch64", "os=linux&arch=aarch64"),
        ] {
            let selected = s.metadata(&format!("{url}?{query}")).await;
            assert_eq!(selected["files"][0]["signature"], item["signature"]);
            let path = project.join(format!("{stem}.{os}.{arch}.json"));
            fs::write(&path, selected.to_string()).unwrap();
            verify(target, Some((os, arch))).unwrap();
            fs::remove_file(path).unwrap();
        }
    }
    let path = project.join("latest.json");
    fs::write(&path, current.to_string()).unwrap();
    for bad in [
        keys["keys"][0].clone(),
        json!({"format":2,"keys":keys["keys"]}),
        json!({"format":1,"keys":[]}),
        json!({"format":1,"keys":[keys["keys"][0],keys["keys"][0]]}),
    ] {
        fs::write(&trusted, bad.to_string()).unwrap();
        assert!(verify("latest", None).is_err());
    }
    fs::write(&trusted, keys.to_string()).unwrap();
    for (key, value) in [
        ("url", json!("/other/1.0.0%2B1/a")),
        ("bytes", json!(4)),
        ("sha256", json!("0".repeat(64))),
        ("signature", json!(Base64::encode_string(&[0; 64]))),
        ("signature", Value::Null),
    ] {
        let mut bad = current.clone();
        bad["files"][0][key] = value;
        fs::write(&path, bad.to_string()).unwrap();
        assert!(verify("latest", None).is_err());
    }
    fs::write(&path, current.to_string()).unwrap();
    fs::write(&artifact, b"xyz").unwrap();
    assert!(verify("latest", None).is_err());
    let mut changed = current.clone();
    changed["files"][0]["sha256"] = json!(sha("xyz"));
    fs::write(&path, changed.to_string()).unwrap();
    assert!(verify("latest", None).is_err());
    fs::write(&artifact, b"abc").unwrap();
    fs::write(&path, current.to_string()).unwrap();
    verify("latest", None).unwrap();
}
