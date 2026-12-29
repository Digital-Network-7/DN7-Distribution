//! Each artifact carries an Ed25519 signature over its 32 raw SHA-256 bytes.
//! Only the migration path reads the old signed JSON documents.
use crate::{
    releases::{expected, verify_dir},
    store::*,
};
use base64ct::{Base64, Encoding};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};
use zeroize::Zeroizing;

const KEY: &str = "signing.key";
pub(crate) const INVALID: Error = Error(
    axum::http::StatusCode::CONFLICT,
    "signature or metadata verification failed",
);

pub(crate) fn valid_digest(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn decode<const N: usize>(s: &str) -> Result<[u8; N]> {
    if s.len() != N * 2
        || !s
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(INVALID);
    }
    let mut bytes = [0; N];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| INVALID)?;
    }
    Ok(bytes)
}
fn read_seed(root: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let path = root.join(KEY);
    let m = path.symlink_metadata()?;
    if !m.is_file() || m.len() != 32 {
        return Err(INVALID);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o777 != 0o600 || m.nlink() != 1 {
            return Err(INVALID);
        }
    }
    Ok(Zeroizing::new(fs::read(path)?))
}
fn write_seed(root: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(root.join(KEY))
        .map_err(|_| INTERNAL)?;
    crate::releases::sync_dir(root)
}

fn public(key: &[u8]) -> Value {
    json!({"format":1,"algorithm":"Ed25519","key_id":sha(key),"public_key":hex(key)})
}
pub fn public_bytes(db: &Connection) -> Result<Vec<u8>> {
    Ok(
        db.query_row("SELECT public_key FROM signing WHERE id=1", [], |r| {
            r.get(0)
        })?,
    )
}
pub fn public_key(db: &Connection) -> Result<Value> {
    Ok(public(&public_bytes(db)?))
}

pub fn verify_file_signature(trusted: &Value, digest: &str, signature: &str) -> Result<()> {
    let [key] = trusted["keys"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err(INVALID);
    };
    let raw = decode::<32>(key["public_key"].as_str().ok_or(INVALID)?)?;
    if trusted["format"] != 1
        || key["format"] != 1
        || key["algorithm"] != "Ed25519"
        || key["key_id"] != sha(raw)
        || signature.len() != 88
    {
        return Err(INVALID);
    }
    let mut buf = [0; 64];
    let sig = Base64::decode(signature, &mut buf).map_err(|_| INVALID)?;
    UnparsedPublicKey::new(&ED25519, raw)
        .verify(&decode::<32>(digest)?, sig)
        .map_err(|_| INVALID)
}

pub fn reserved(path: &str) -> bool {
    matches!(
        path.split('/').next(),
        Some("manifest.json" | "manifest.sig" | "manifest.json.sig")
    )
}

pub fn initialize(db: &Connection, root: &Path) -> Result<()> {
    if !root.join(KEY).try_exists()? {
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *seed).map_err(|_| INTERNAL)?;
        write_seed(root, &*seed)?;
    }
    let key = Ed25519KeyPair::from_seed_unchecked(&read_seed(root)?).map_err(|_| INVALID)?;
    db.execute(
        "INSERT INTO signing(id,public_key) VALUES(1,?)",
        [key.public_key().as_ref()],
    )?;
    Ok(())
}

pub struct Signer(Ed25519KeyPair);
pub struct SignedFile {
    id: String,
    size: u64,
    digest: String,
    signature: [u8; 64],
}

impl Signer {
    pub fn open(root: &Path, public: &[u8]) -> Result<Self> {
        let key = Ed25519KeyPair::from_seed_unchecked(&read_seed(root)?).map_err(|_| INVALID)?;
        if key.public_key().as_ref() != public {
            return Err(INVALID);
        }
        Ok(Self(key))
    }

    // Only called with files that have passed verify_dir. Signing can take
    // place outside the write lock even on releases with thousands of files.
    pub fn sign_files(&self, files: Vec<(String, u64, String)>) -> Result<Vec<SignedFile>> {
        files
            .into_iter()
            .map(|(id, size, digest)| {
                let hash = decode::<32>(&digest)?;
                let signature = self
                    .0
                    .sign(&hash)
                    .as_ref()
                    .try_into()
                    .map_err(|_| INVALID)?;
                Ok(SignedFile {
                    id,
                    size,
                    digest,
                    signature,
                })
            })
            .collect()
    }
}

pub fn save(db: &Connection, release: &str, files: &[SignedFile]) -> Result<()> {
    let mut update = db.prepare(
        "UPDATE files SET signature=? WHERE id=? AND release=? AND bytes=? AND sha256=? AND ready=1",
    )?;
    for f in files {
        if update.execute(params![
            f.signature.as_slice(),
            f.id,
            release,
            f.size as i64,
            f.digest
        ])? != 1
        {
            return Err(CONFLICT);
        }
    }
    Ok(())
}

// Compare the old signed data to the catalog, including explicit null platform
// overrides. A v1 signature predates os/arch and covers neither field.
fn check_manifest(db: &Connection, id: &str, public_key: &[u8], version: i64) -> Result<()> {
    let (doc, envelope, digest): (String, String, String) = db.query_row(
        "SELECT document,signature,digest FROM manifests WHERE release=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let sig: Value = serde_json::from_str(&envelope).map_err(|_| INVALID)?;
    let key_id = sha(public_key);
    if sig["key_id"] != key_id
        || sig["format"] != 1
        || sig["algorithm"] != "Ed25519"
        || sha(&doc) != digest
    {
        return Err(INVALID);
    }
    let signature = decode::<64>(sig["signature"].as_str().ok_or(INVALID)?)?;
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(doc.as_bytes(), &signature)
        .map_err(|_| INVALID)?;
    let mut record = rows(
        db,
        "SELECT project,version,channel,updated published_at FROM releases WHERE id=?",
        [id],
    )?
    .pop()
    .ok_or(INVALID)?;
    record["type"] = json!("manifest");
    record["algorithm"] = json!("Ed25519");
    record["format"] = json!(1);
    record["key_id"] = json!(key_id);
    let query = if version == 1 {
        "SELECT path,bytes,sha256 FROM files WHERE release=? ORDER BY path"
    } else {
        "SELECT path,bytes,sha256,os,arch FROM files WHERE release=? ORDER BY path"
    };
    record["files"] = rows(db, query, [id])?.into();
    if serde_json::from_str::<Value>(&doc).map_err(|_| INVALID)? != record {
        return Err(INVALID);
    }
    Ok(())
}

/// Offline migration. The caller holds the site lock and a single transaction.
pub fn upgrade(db: &Connection, root: &Path, version: i64) -> Result<()> {
    let public_key = public_bytes(db)?;
    let key = Signer::open(root, &public_key)?;
    let ids = db
        .prepare("SELECT id FROM releases WHERE status='published'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in &ids {
        check_manifest(db, id, &public_key, version)?;
    }
    if version == 1 {
        let mut update = db.prepare("UPDATE files SET os=?,arch=? WHERE id=?")?;
        let mut st = db.prepare("SELECT id,path FROM files ORDER BY id")?;
        let mut cursor = st.query([])?;
        while let Some(f) = cursor.next()? {
            let (os, arch) = crate::platform::infer(&f.get::<_, String>(1)?);
            update.execute(params![os, arch, f.get::<_, String>(0)?])?;
        }
    }
    db.execute_batch(include_str!("v4.sql"))?;
    let verifier = UnparsedPublicKey::new(&ED25519, &public_key);
    for id in ids {
        let files = expected(db, &id)?;
        if !valid_digest(&id)
            || files.iter().any(|(fid, _, _)| !valid_digest(fid))
            || db.query_row("SELECT count(*) FROM files WHERE release=?", [&id], |r| {
                r.get::<_, i64>(0)
            })? != files.len() as i64
        {
            return Err(INVALID);
        }
        verify_dir(&root.join("releases").join(&id), &files)?;
        let signed = key.sign_files(files)?;
        for file in &signed {
            verifier
                .verify(&decode::<32>(&file.digest)?, &file.signature)
                .map_err(|_| INVALID)?;
        }
        save(db, &id, &signed)?;
    }
    Ok(())
}
