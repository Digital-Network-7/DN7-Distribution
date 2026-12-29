//! Offline verification of files from one HTTPS metadata response.
//! The signature authenticates the file digest. Release and platform selection
//! come from HTTPS and are not authenticated by the offline verifier.
use crate::{
    platform::{PlatformField, PlatformInput, valid_arch, valid_os},
    public::encode,
    signing::{INVALID, verify_file_signature},
    store::{BAD, Result, existing_file, hex},
};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    version: String,
    files: Vec<Artifact>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    url: String,
    bytes: u64,
    sha256: String,
    signature: String,
    #[serde(default)]
    os: PlatformField,
    #[serde(default)]
    arch: PlatformField,
}

fn component(name: &str) -> bool {
    !name.contains('\\')
        && !name.chars().any(char::is_control)
        && Path::new(name).file_name().is_some_and(|part| part == name)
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

fn decode_component(encoded: &str) -> Result<Cow<'_, str>> {
    let part = percent_decode_str(encoded)
        .decode_utf8()
        .map_err(|_| INVALID)?;
    if !component(&part) || encode(&part) != encoded {
        return Err(INVALID);
    }
    Ok(part)
}

fn verify_artifact(dir: &Path, relative: &str, item: &Artifact, trusted: &Value) -> Result<()> {
    let mut path = dir.to_owned();
    for encoded in relative.split('/') {
        path.push(decode_component(encoded)?.as_ref());
        if path.is_symlink() {
            return Err(BAD);
        }
    }
    let mut file = existing_file(&path)?;
    let mut hash = Sha256::new();
    let mut bytes = [0u8; 65536];
    let mut len = 0u64;
    loop {
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
        len += count as u64;
    }
    let digest = hex(&hash.finalize());
    if len != item.bytes || digest != item.sha256 {
        return Err(INVALID);
    }
    verify_file_signature(trusted, &digest, &item.signature)
}

/// Verify all files named in the requested response. No detached metadata
/// signature or additional unfiltered version manifest is required.
pub fn verify_mirror(
    root: &Path,
    pinned: &Path,
    project: &str,
    requested: &str,
    platform: Option<(&str, &str)>,
) -> Result<()> {
    if !component(requested) {
        return Err(BAD);
    }
    let (os, arch) = platform.unwrap_or(("-", "-"));
    if platform == Some(("-", "-"))
        || (os != "-" && !valid_os(os))
        || (arch != "-" && !valid_arch(arch))
    {
        return Err(BAD);
    }
    let trusted: Value = serde_json::from_reader(fs::File::open(pinned)?).map_err(|_| INVALID)?;
    let project_dir = child_dir(root, project)?;
    let pointer = matches!(requested, "latest" | "preview");
    let path = match (pointer, platform) {
        (true, None) => project_dir.join(format!("{requested}.json")),
        (true, Some(_)) => project_dir.join(format!("{requested}.{os}.{arch}.json")),
        (false, None) => child_dir(&project_dir, requested)?.join("manifest.json"),
        // Keep filtered metadata outside the uploaded file tree.
        (false, Some(_)) => project_dir.join(format!("manifest@{requested}.{os}.{arch}.json")),
    };
    let selected: Selection =
        serde_json::from_reader(std::io::BufReader::new(existing_file(&path)?))
            .map_err(|_| INVALID)?;
    if selected.files.is_empty() || (!pointer && selected.version != requested) {
        return Err(INVALID);
    }
    let dir = child_dir(&project_dir, &selected.version)?;
    let base = format!("/{}/{}/", encode(project), encode(&selected.version));
    let mut seen = HashSet::new();
    for file in &selected.files {
        if file.os.is_omitted() != (os != "-") || file.arch.is_omitted() != (arch != "-") {
            return Err(INVALID);
        }
        PlatformInput::resolve_fields("", &file.os, &file.arch)?;
        let relative = file.url.strip_prefix(&base).ok_or(INVALID)?;
        if !seen.insert(relative) {
            return Err(INVALID);
        }
        verify_artifact(&dir, relative, file, &trusted)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::sha;
    use base64ct::{Base64, Encoding};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    // Build a signed artifact independently of the publication and migration code.
    fn fixture(root: &Path) -> Value {
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let public = key.public_key().as_ref();
        let trusted = json!({"format":1,"keys":[{"format":1,"algorithm":"Ed25519",
            "key_id":sha(public),"public_key":hex(public)}]});
        fs::write(root.join("keys.json"), trusted.to_string()).unwrap();
        fs::create_dir_all(root.join("demo/v1+2/bin")).unwrap();
        fs::write(root.join("demo/v1+2/bin/app #"), b"x").unwrap();
        let sig = key.sign(&Sha256::digest(b"x"));
        json!({"version":"v1+2","files":[{
            "url":"/demo/v1%2B2/bin/app%20%23","bytes":1,"sha256":sha(b"x"),
            "signature":Base64::encode_string(sig.as_ref())
        }]})
    }

    fn check(
        root: &Path,
        name: &str,
        record: &Value,
        target: &str,
        filters: Option<(&str, &str)>,
    ) -> Result<()> {
        fs::write(root.join("demo").join(name), record.to_string())?;
        verify_mirror(root, &root.join("keys.json"), "demo", target, filters)
    }

    #[test]
    fn filtered_pointer_needs_only_one_json_and_artifacts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut record = fixture(root);
        let run = |doc: &Value| {
            check(
                root,
                "latest.linux.aarch64.json",
                doc,
                "latest",
                Some(("linux", "aarch64")),
            )
        };
        run(&record).unwrap();
        let file = &record["files"][0];
        for invalid in [json!([]), json!([file, file])] {
            let mut bad = record.clone();
            bad["files"] = invalid;
            assert!(run(&bad).is_err());
        }
        for (field, value) in [
            ("signature", json!("untrusted")),
            ("sha256", json!(sha(b"z"))),
            ("bytes", json!(2)),
            ("url", json!("/other/v1%2B2/bin/app%20%23")),
            ("url", json!("/demo/v1%2B2/bin/app #")),
            ("arch", json!("aarch64")),
        ] {
            let mut bad = record.clone();
            bad["files"][0][field] = value;
            assert!(run(&bad).is_err(), "{field}");
        }
        // The signature must fail even if a replacement has the expected size
        // and somebody also changed the SHA-256 in the unsigned JSON.
        fs::write(root.join("demo/v1+2/bin/app #"), b"z").unwrap();
        record["files"][0]["sha256"] = json!(sha(b"z"));
        assert!(run(&record).is_err());
    }

    #[test]
    fn fixed_version_and_partial_selector_match_the_json_layout() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut record = fixture(root);
        let run = |doc: &Value| {
            check(
                root,
                "manifest@v1+2.-.x86.json",
                doc,
                "v1+2",
                Some(("-", "x86")),
            )
        };
        assert!(run(&record).is_err());
        record["files"][0]["os"] = Value::Null;
        run(&record).unwrap();
        record["files"][0]["os"] = json!("wrong");
        assert!(run(&record).is_err());
        record["files"][0]["os"] = json!("linux");
        record["version"] = json!("other");
        assert!(run(&record).is_err());
        record["version"] = json!("v1+2");
        record["files"][0]["arch"] = json!("x86");
        check(root, "v1+2/manifest.json", &record, "v1+2", None).unwrap();
        check(root, "preview.json", &record, "preview", None).unwrap();
    }

    #[test]
    fn only_canonical_single_path_segments_are_allowed() {
        for invalid in [
            "", ".", "..", "%2E", "%2e%2e", "a%2Fb", "a%5Cb", "%00", "%FF", "%", "%zz", "%61", "?",
            "app#", "a b",
        ] {
            assert!(decode_component(invalid).is_err(), "{invalid}");
        }
        assert_eq!(decode_component("a%2B%23").unwrap(), "a+#");
        assert_eq!(decode_component("%E5%8C%85").unwrap(), "包");
    }

    #[cfg(unix)]
    #[test]
    fn artifact_symlink_is_rejected_even_for_identical_content() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let record = fixture(root);
        let dir = root.join("demo/v1+2/bin");
        fs::rename(&dir, root.join("other")).unwrap();
        symlink(root.join("other"), dir).unwrap();
        assert!(
            check(
                root,
                "latest.linux.x86.json",
                &record,
                "latest",
                Some(("linux", "x86"))
            )
            .is_err()
        );
    }
}
