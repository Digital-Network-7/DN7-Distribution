//! Offline verification of a signed platform resolution and its subset of a release.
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
    path::Path,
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

fn read_signed(
    dir: &Path,
    name: &str,
    trusted: &Value,
    kind: &str,
    digest: Option<&Value>,
) -> Result<Value> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(BAD);
    }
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
        let authority = origin.strip_prefix("https://").ok_or(INVALID)?;
        if authority.contains('@') || authority.parse::<axum::http::uri::Authority>().is_err() {
            return Err(INVALID);
        }
    }
    Ok(base)
}

fn verify_subset(dir: &Path, base: &str, release: &Value, resolution: &Value) -> Result<()> {
    let mut expected = HashMap::new();
    for file in release["files"].as_array().ok_or(INVALID)? {
        if file["os"] == resolution["os"] && file["arch"] == resolution["arch"] {
            let name = file["path"].as_str().ok_or(INVALID)?;
            if expected.insert(name, file).is_some() {
                return Err(INVALID);
            }
        }
    }
    let files = resolution["files"].as_array().ok_or(INVALID)?;
    if files.is_empty() || files.len() != expected.len() {
        return Err(INVALID);
    }
    for file in files {
        let path = file["path"].as_str().ok_or(INVALID)?;
        let entry = expected.remove(path).ok_or(INVALID)?;
        let encoded = path.split('/').map(encode).collect::<Vec<_>>().join("/");
        if file["url"] != format!("{base}{encoded}")
            || file["bytes"] != entry["bytes"]
            || file["sha256"] != entry["sha256"]
        {
            return Err(INVALID);
        }
        verify_file(dir, entry)?;
    }
    Ok(())
}

/// Verify the selected update against pinned keys and the last accepted sequence.
pub fn verify_platform(
    root: &Path,
    pinned: &Path,
    project: &str,
    track: &str,
    os: &str,
    arch: &str,
    minimum: i64,
) -> Result<()> {
    if !component(project)
        || !matches!(track, "latest" | "preview")
        || !valid_os(os)
        || !valid_arch(arch)
        || minimum < 0
    {
        return Err(BAD);
    }
    let trusted = serde_json::from_str(&fs::read_to_string(pinned)?).map_err(|_| INVALID)?;
    let project_dir = root.join(project);
    let name = format!("resolve.{track}.{os}.{arch}.json");
    let resolution = read_signed(&project_dir, &name, &trusted, "resolution", None)?;
    let version = resolution["version"].as_str().ok_or(INVALID)?;
    if resolution["project"] != project
        || resolution["track"] != track
        || resolution["os"] != os
        || resolution["arch"] != arch
        || !component(version)
        || !(resolution["channel"] == "stable"
            || (track == "preview" && resolution["channel"] == "preview"))
        || resolution["expires"].as_i64().ok_or(INVALID)? <= now()
        || resolution["sequence"].as_i64().ok_or(INVALID)? < minimum
    {
        return Err(INVALID);
    }
    let base = release_url(
        resolution["manifest_url"].as_str().ok_or(INVALID)?,
        project,
        version,
    )?;
    let dir = project_dir.join(version);
    let release = read_signed(
        &dir,
        "manifest.json",
        &trusted,
        "manifest",
        Some(&resolution["manifest_sha256"]),
    )?;
    if release["project"] != project
        || release["version"] != version
        || release["channel"] != resolution["channel"]
    {
        return Err(INVALID);
    }
    verify_subset(&dir, base, &release, &resolution)?;
    println!("sequence {}", resolution["sequence"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn manifest_urls_use_the_encoded_release_path_and_an_optional_https_origin() {
        for origin in ["", "https://example.org:8443", "https://[::1]"] {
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
        let a = json!({"path":"a","bytes":1,"sha256":digest,"url":"/demo/v1/a"});
        let b = json!({"path":"b","bytes":1,"sha256":digest,"url":"/demo/v1/b"});
        let check = |files: Value| {
            let resolution = json!({"os":"linux","arch":"x86","files":files});
            verify_subset(dir, "/demo/v1/", &release, &resolution)
        };
        check(json!([b, a])).unwrap();
        for bad in [json!([]), json!([a]), json!([a, a]), json!([a, b, a])] {
            assert!(check(bad).is_err());
        }
        for field in ["bytes", "sha256", "url", "path"] {
            let mut changed = b.clone();
            changed[field] = json!("wrong");
            assert!(check(json!([a, changed])).is_err());
        }
    }
}
