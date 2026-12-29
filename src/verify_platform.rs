//! Verify a platform pointer or filtered manifest against its signed full release.
use crate::{
    platform::{valid_arch, valid_os},
    public::encode,
    signing::{INVALID, verify},
    store::{BAD, Result, existing_file, hex, now, sha},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{Read, read_to_string},
    path::{Path, PathBuf},
};

fn component(name: &str) -> bool {
    !name.contains('\\') && Path::new(name).file_name().is_some_and(|part| part == name)
}

/// Verify one local artifact without following symlinks or buffering the whole file.
pub(crate) fn verify_file(dir: &Path, f: &Value) -> Result<()> {
    let mut path = dir.to_owned();
    for part in f["path"].as_str().ok_or(INVALID)?.split('/') {
        if !component(part) {
            return Err(BAD);
        }
        path.push(part);
        if path.is_symlink() {
            return Err(BAD);
        }
    }
    let mut file = existing_file(&path)?;
    let mut hash = Sha256::new();
    let mut len = 0u64;
    let mut bytes = [0u8; 65536];
    loop {
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
        len += count as u64;
    }
    if f["bytes"] != len || f["sha256"] != hex(&hash.finalize()) {
        return Err(INVALID);
    }
    Ok(())
}

fn child_dir(parent: &Path, name: &str) -> Result<PathBuf> {
    if !component(name) {
        return Err(BAD);
    }
    let dir = parent.join(name);
    if !dir.symlink_metadata()?.is_dir() {
        return Err(BAD);
    }
    Ok(dir)
}

fn read_signed(
    dir: &Path,
    name: &str,
    trusted: &Value,
    kind: &str,
    digest: Option<&Value>,
) -> Result<Value> {
    let doc = read_to_string(existing_file(&dir.join(name))?)?;
    if digest.is_some_and(|d| *d != sha(&doc)) {
        return Err(INVALID);
    }
    let sig = read_to_string(existing_file(&dir.join(format!("{name}.sig")))?)?;
    verify(trusted, &doc, &sig, kind)
}

fn release_url<'a>(manifest: &'a str, project: &str, version: &str) -> Result<&'a str> {
    let base = manifest.strip_suffix("manifest.json").ok_or(INVALID)?;
    let origin = base
        .strip_suffix(&format!("/{}/{}/", encode(project), encode(version)))
        .ok_or(INVALID)?;
    if !origin.is_empty() {
        let (scheme, authority) = origin.split_once("://").ok_or(INVALID)?;
        if !scheme.eq_ignore_ascii_case("https")
            || authority.contains('@')
            || authority.parse::<axum::http::uri::Authority>().is_err()
        {
            return Err(INVALID);
        }
    }
    Ok(base)
}

fn verify_subset(dir: &Path, base: &str, release: &Value, selected: &Value) -> Result<()> {
    let mut expected = HashMap::new();
    let os = selected.get("os").ok_or(INVALID)?;
    let arch = selected.get("arch").ok_or(INVALID)?;
    for file in release["files"].as_array().ok_or(INVALID)? {
        if (os.is_null() || file["os"] == *os) && (arch.is_null() || file["arch"] == *arch) {
            let name = file["path"].as_str().ok_or(INVALID)?;
            if expected.insert(name, file).is_some() {
                return Err(INVALID);
            }
        }
    }
    let files = selected["files"].as_array().ok_or(INVALID)?;
    if files.is_empty() || files.len() != expected.len() {
        return Err(INVALID);
    }
    for file in files {
        let path = file["path"].as_str().ok_or(INVALID)?;
        let entry = expected.remove(path).ok_or(INVALID)?;
        let encoded = path.split('/').map(encode).collect::<Vec<_>>().join("/");
        if file["url"] != format!("{base}{encoded}") {
            return Err(INVALID);
        }
        for field in ["bytes", "sha256", "os", "arch"] {
            if file.get(field).ok_or(INVALID)? != entry.get(field).ok_or(INVALID)? {
                return Err(INVALID);
            }
        }
        verify_file(dir, entry)?;
    }
    Ok(())
}

/// A dash in the filename must correspond to an explicit null in the signed selector.
fn dimension(record: &Value, field: &str, arg: &str) -> bool {
    record
        .get(field)
        .is_some_and(|v| if arg == "-" { v.is_null() } else { v == arg })
}

/// Verify a platform selection. Only pointers carry a rollback sequence.
pub fn verify_platform(
    root: &Path,
    pinned: &Path,
    project: &str,
    requested: &str,
    os: &str,
    arch: &str,
    minimum: Option<i64>,
) -> Result<()> {
    let pointer = matches!(requested, "latest" | "preview");
    if (os == "-" && arch == "-")
        || (os != "-" && !valid_os(os))
        || (arch != "-" && !valid_arch(arch))
        || minimum.is_some_and(|n| !pointer || n < 0)
    {
        return Err(BAD);
    }
    let trusted = serde_json::from_str(&fs::read_to_string(pinned)?).map_err(|_| INVALID)?;
    let project_dir = child_dir(root, project)?;
    let (dir, selected) = if pointer {
        let name = format!("{requested}.{os}.{arch}.json");
        let record = read_signed(&project_dir, &name, &trusted, "resolution", None)?;
        if record["name"] != requested
            || !(record["channel"] == "stable"
                || (requested == "preview" && record["channel"] == "preview"))
            || record["expires"].as_i64().ok_or(INVALID)? <= now()
            || record["sequence"].as_i64().ok_or(INVALID)? < minimum.unwrap_or_default()
        {
            return Err(INVALID);
        }
        let version = record["version"].as_str().ok_or(INVALID)?;
        (child_dir(&project_dir, version)?, record)
    } else {
        let dir = child_dir(&project_dir, requested)?;
        // Keep metadata out of the uploaded file tree. '@' cannot occur in a version.
        let name = format!("manifest@{requested}.{os}.{arch}.json");
        let record = read_signed(&project_dir, &name, &trusted, "filtered_manifest", None)?;
        if record["version"] != requested
            || !record["published_at"].is_i64()
            || ["sequence", "expires", "name"]
                .iter()
                .any(|field| record.get(field).is_some())
        {
            return Err(INVALID);
        }
        crate::versions::valid_channel(record["channel"].as_str().ok_or(INVALID)?)?;
        (dir, record)
    };
    if selected["project"] != project
        || selected.get("track").is_some()
        || !dimension(&selected, "os", os)
        || !dimension(&selected, "arch", arch)
    {
        return Err(INVALID);
    }
    let version = selected["version"].as_str().ok_or(INVALID)?;
    let base = release_url(
        selected["manifest_url"].as_str().ok_or(INVALID)?,
        project,
        version,
    )?;
    let release = read_signed(
        &dir,
        "manifest.json",
        &trusted,
        "manifest",
        Some(&selected["manifest_sha256"]),
    )?;
    if release["project"] != project
        || release["version"] != version
        || release["channel"] != selected["channel"]
        || (!pointer && release["published_at"] != selected["published_at"])
    {
        return Err(INVALID);
    }
    verify_subset(&dir, base, &release, &selected)?;
    if pointer {
        println!("sequence {}", selected["sequence"]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    // Use real signatures even on deliberately inconsistent metadata.
    fn signed(root: &Path, path: &str, mut record: Value) -> String {
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let public = key.public_key().as_ref();
        let mut envelope = json!({"format":1,"algorithm":"Ed25519","key_id":sha(public)});
        record
            .as_object_mut()
            .unwrap()
            .extend(envelope.as_object().unwrap().clone());
        let body = record.to_string();
        let mut trusted = envelope.clone();
        trusted["public_key"] = json!(hex(public));
        fs::write(
            root.join("keys.json"),
            json!({"format":1,"keys":[trusted]}).to_string(),
        )
        .unwrap();
        envelope["signature"] = json!(hex(key.sign(body.as_bytes()).as_ref()));
        fs::write(root.join(path), &body).unwrap();
        fs::write(root.join(format!("{path}.sig")), envelope.to_string()).unwrap();
        sha(body)
    }

    fn mirror(root: &Path, channel: &str) -> Value {
        fs::create_dir_all(root.join("demo/v1")).unwrap();
        fs::write(root.join("demo/v1/app"), b"x").unwrap();
        let mut file =
            json!({"path":"app","bytes":1,"sha256":sha(b"x"),"os":"linux","arch":"x86_64"});
        let digest = signed(
            root,
            "demo/v1/manifest.json",
            json!({
                "type":"manifest","project":"demo","version":"v1",
                "channel":channel,"published_at":123,"files":[file]
            }),
        );
        file["url"] = json!("/demo/v1/app");
        json!({"project":"demo","version":"v1","channel":channel,
               "os":"linux","arch":"x86_64","files":[file],
               "manifest_url":"/demo/v1/manifest.json","manifest_sha256":digest})
    }

    #[test]
    fn platform_pointer_binds_name_selector_expiry_and_minimum() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut record = mirror(root, "preview");
        record["type"] = json!("resolution");
        record["name"] = json!("preview");
        record["arch"] = Value::Null;
        record["expires"] = json!(now() + 3600);
        record["sequence"] = json!(42);
        let check = |doc: Value, min| {
            signed(root, "demo/preview.linux.-.json", doc);
            verify_platform(
                root,
                &root.join("keys.json"),
                "demo",
                "preview",
                "linux",
                "-",
                min,
            )
        };
        check(record.clone(), Some(42)).unwrap();
        assert!(check(record.clone(), Some(43)).is_err());
        for (key, value) in [
            ("name", json!("latest")),
            ("arch", json!("x86_64")),
            ("expires", json!(now())),
            ("manifest_sha256", json!("other")),
            ("manifest_url", json!("/demo/v2/manifest.json")),
        ] {
            let mut bad = record.clone();
            bad[key] = value;
            assert!(check(bad, None).is_err(), "{key}");
        }
        record.as_object_mut().unwrap().remove("arch");
        assert!(check(record, None).is_err());
    }

    #[test]
    fn fixed_version_allows_none_and_requires_matching_publication_without_pointer_fields() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut record = mirror(root, "none");
        record["type"] = json!("filtered_manifest");
        record["published_at"] = json!(123);
        let check = |doc: Value, min| {
            signed(root, "demo/manifest@v1.linux.x86_64.json", doc);
            verify_platform(
                root,
                &root.join("keys.json"),
                "demo",
                "v1",
                "linux",
                "x86_64",
                min,
            )
        };
        check(record.clone(), None).unwrap();
        assert!(check(record.clone(), Some(0)).is_err());
        assert!(check(record.clone(), Some(1)).is_err());
        for (field, value) in [
            ("published_at", json!(124)),
            ("name", json!("latest")),
            ("sequence", json!(1)),
            ("expires", Value::Null),
            ("channel", json!("stable")),
            ("version", json!("v2")),
        ] {
            let mut bad = record.clone();
            bad[field] = value;
            assert!(check(bad, None).is_err(), "{field}");
        }
        fs::write(root.join("demo/v1/manifest.json.sig"), b"{}").unwrap();
        assert!(check(record, None).is_err());
    }

    #[test]
    fn manifest_urls_use_the_encoded_release_path_and_an_optional_https_origin() {
        for origin in [
            "",
            "https://example.org:8443",
            "https://[::1]",
            "HTTPS://mirror.example",
        ] {
            let base = format!("{origin}/demo/v1%2B2/");
            let url = format!("{base}manifest.json");
            assert_eq!(release_url(&url, "demo", "v1+2").unwrap(), base);
        }
        for invalid in [
            "http://example.org/demo/v1/manifest.json",
            "https://user@example.org/demo/v1/manifest.json",
            "https://example.org/extra/demo/v1/manifest.json",
            "/other/v1/manifest.json",
            "/demo/v2/manifest.json",
            "/demo/v1/manifest.json?x=1",
        ] {
            assert!(release_url(invalid, "demo", "v1").is_err());
        }
    }

    #[test]
    fn exactly_the_selected_artifacts_must_match_regardless_of_order() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let digest = sha(b"x");
        for name in ["a", "b"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let release = json!({"files":[
            {"path":"a","bytes":1,"sha256":digest,"os":"linux","arch":"x86"},
            {"path":"b","bytes":1,"sha256":digest,"os":"linux","arch":"x86"},
            {"path":"c","bytes":1,"sha256":digest,"os":"linux","arch":"arm"}
        ]});
        let a = json!({"path":"a","bytes":1,"sha256":digest,"os":"linux","arch":"x86","url":"/demo/v1/a"});
        let b = json!({"path":"b","bytes":1,"sha256":digest,"os":"linux","arch":"x86","url":"/demo/v1/b"});
        let check = |files: Value| {
            let resolution = json!({"os":"linux","arch":"x86","files":files});
            verify_subset(dir, "/demo/v1/", &release, &resolution)
        };
        check(json!([b, a])).unwrap();
        for bad in [json!([]), json!([a]), json!([a, a]), json!([a, b, a])] {
            assert!(check(bad).is_err());
        }
        for field in ["bytes", "sha256", "url", "path", "os", "arch"] {
            let mut changed = b.clone();
            changed[field] = json!("wrong");
            assert!(check(json!([a, changed])).is_err());
        }
    }

    #[test]
    fn arch_only_requires_every_match_including_files_without_an_os() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        for name in ["a", "b"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let digest = sha(b"x");
        let release = json!({"files":[
            {"path":"a","bytes":1,"sha256":digest,"os":null,"arch":"arm"},
            {"path":"b","bytes":1,"sha256":digest,"os":"linux","arch":"arm"},
            {"path":"c","bytes":1,"sha256":digest,"os":"linux","arch":null}
        ]});
        let mut selected = json!({"os":null,"arch":"arm","files":[
            {"path":"a","bytes":1,"sha256":digest,"os":null,"arch":"arm","url":"/demo/v1/a"},
            {"path":"b","bytes":1,"sha256":digest,"os":"linux","arch":"arm","url":"/demo/v1/b"}
        ]});
        let check = |doc: &Value| verify_subset(dir, "/demo/v1/", &release, doc);
        check(&selected).unwrap();
        selected["files"][0].as_object_mut().unwrap().remove("os");
        assert!(check(&selected).is_err());
        selected["files"][0]["os"] = Value::Null;
        selected["files"].as_array_mut().unwrap().pop();
        assert!(check(&selected).is_err());
    }
}
