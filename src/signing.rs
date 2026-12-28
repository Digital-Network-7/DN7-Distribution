//! Ed25519 over exact UTF-8 JSON bytes. Only the public key and signatures enter SQLite.
use crate::store::*;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const KEY: &str = "signing.key";
const INVALID: Error = Error(
    axum::http::StatusCode::CONFLICT,
    "signature or metadata verification failed",
);
const CLOCK: Error = Error(
    axum::http::StatusCode::SERVICE_UNAVAILABLE,
    "clock behind pointer sequence",
);
const TTL: i64 = 86400;

fn millis() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CLOCK)?
        .as_millis() as i64)
}
fn highest(db: &Connection) -> Result<i64> {
    Ok(
        db.query_row("SELECT coalesce(max(sequence),0) FROM pointers", [], |r| {
            r.get(0)
        })?,
    )
}
fn clock_behind(time: i64, previous: i64) -> bool {
    previous.saturating_sub(time) > 1000
}

fn next_sequence(time: i64, previous: i64) -> Result<i64> {
    if clock_behind(time, previous) {
        return Err(CLOCK);
    }
    Ok(time.max(previous.checked_add(1).ok_or(CLOCK)?))
}

#[test]
fn same_millisecond_and_clock_tolerance() {
    let t = 1_800_000_000_000;
    assert_eq!(next_sequence(t, t - 10).unwrap(), t);
    assert_eq!(next_sequence(t, t).unwrap(), t + 1);
    assert_eq!(next_sequence(t, t + 999).unwrap(), t + 1000);
    assert_eq!(next_sequence(t, t + 1000).unwrap(), t + 1001);
    assert_eq!(next_sequence(t, t + 1001).unwrap_err().0, CLOCK.0);
}

pub fn clock_alert(db: &Connection) -> Result<bool> {
    Ok(clock_behind(millis()?, highest(db)?))
}
fn checked_time(db: &Connection) -> Result<i64> {
    let time = millis()?;
    if clock_behind(time, highest(db)?) {
        eprintln!("ALERT: system clock behind recorded pointer sequence, signing suspended");
        return Err(CLOCK);
    }
    Ok(time)
}

fn decode(hex: &str) -> Result<Vec<u8>> {
    if !hex.is_ascii() || !hex.len().is_multiple_of(2) {
        return Err(INVALID);
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| INVALID))
        .collect()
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

struct Signer {
    key: Ed25519KeyPair,
    id: String,
}
fn public(key: &[u8]) -> Value {
    json!({"format":1,"algorithm":"Ed25519","key_id":sha(key),"public_key":hex(key)})
}
pub fn public_key(db: &Connection) -> Result<Value> {
    let bytes: Vec<u8> = db.query_row("SELECT public_key FROM signing", [], |r| r.get(0))?;
    Ok(public(&bytes))
}
impl Signer {
    fn open(root: &Path, db: &Connection) -> Result<Self> {
        let key = Ed25519KeyPair::from_seed_unchecked(&read_seed(root)?).map_err(|_| INVALID)?;
        let id = sha(key.public_key().as_ref());
        if id != public_key(db)?["key_id"] {
            return Err(INVALID);
        }
        Ok(Self { key, id })
    }
    fn sign(&self, mut record: Value) -> (String, String) {
        record["format"] = json!(1);
        record["key_id"] = json!(self.id);
        record["algorithm"] = json!("Ed25519");
        let body = record.to_string();
        let signature = hex(self.key.sign(body.as_bytes()).as_ref());
        (
            body,
            json!({"format":1,"key_id":self.id,"algorithm":"Ed25519","signature":signature})
                .to_string(),
        )
    }
}

fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or(INVALID)
}
fn parse(v: &str) -> Result<Value> {
    serde_json::from_str(v).map_err(|_| INVALID)
}
fn verify(trusted: &Value, body: &str, sig: &str, kind: &str) -> Result<Value> {
    let envelope = parse(sig)?;
    if trusted["format"] != 1 {
        return Err(INVALID);
    }
    let mut matches = trusted["keys"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter(|k| k["key_id"] == envelope["key_id"]);
    let key = matches.next().ok_or(INVALID)?;
    if matches.next().is_some() {
        return Err(INVALID);
    }
    let raw = decode(text(&key["public_key"])?)?;
    let bytes = decode(text(&envelope["signature"])?)?;
    UnparsedPublicKey::new(&ED25519, &raw)
        .verify(body.as_bytes(), &bytes)
        .map_err(|_| INVALID)?;
    let record = parse(body)?;
    let id = sha(&raw);
    if record["type"] != kind
        || [key, &envelope, &record]
            .iter()
            .any(|x| x["format"] != 1 || x["key_id"] != id || x["algorithm"] != "Ed25519")
    {
        return Err(INVALID);
    }
    Ok(record)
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

fn manifest(db: &Connection, id: &str) -> Result<Value> {
    let mut record = rows(
        db,
        "SELECT project,version,channel,updated published_at FROM releases
        WHERE id=? AND status='published'",
        [id],
    )?
    .pop()
    .ok_or(MISSING)?;
    record["type"] = json!("manifest");
    record["files"] = rows(
        db,
        "SELECT path,bytes,sha256 FROM files WHERE release=? ORDER BY path",
        [id],
    )?
    .into();
    Ok(record)
}
fn sign_manifest(db: &Connection, key: &Signer, id: &str) -> Result<()> {
    let (doc, sig) = key.sign(manifest(db, id)?);
    db.execute(
        "INSERT INTO manifests VALUES(?,?,?,?) ON CONFLICT(release) DO UPDATE SET
       document=excluded.document,signature=excluded.signature,digest=excluded.digest",
        params![id, doc, sig, sha(doc.as_bytes())],
    )?;
    Ok(())
}

fn sign_pointers(db: &Connection, key: &Signer, project: Option<&str>) -> Result<()> {
    let time = checked_time(db)?;
    let expires = time / 1000 + TTL;
    let list=rows(db,"SELECT p.project,p.name,p.target version,p.sequence,m.digest manifest_sha256
        FROM pointers p LEFT JOIN releases r ON r.project=p.project AND r.version=p.target AND r.status='published'
        LEFT JOIN manifests m ON m.release=r.id WHERE (?1 IS NULL OR p.project=?1)",[project])?;
    for mut item in list {
        if !item["version"].is_null() && item["manifest_sha256"].is_null() {
            return Err(INVALID);
        }
        let old = item["sequence"].as_i64().ok_or(INTERNAL)?;
        let sequence = next_sequence(time, old)?;
        item["sequence"] = json!(sequence);
        item["expires"] = json!(expires);
        item["type"] = json!("pointer");
        let project = text(&item["project"])?;
        let name = text(&item["name"])?;
        let (doc, sig) = key.sign(item.clone());
        db.execute("UPDATE pointers SET sequence=?,expires=?,document=?,signature=? WHERE project=? AND name=?",
            params![sequence,expires,doc,sig,project,name])?;
    }
    Ok(())
}

pub fn sign(db: &Connection, root: &Path, project: &str, release: Option<&str>) -> Result<()> {
    checked_time(db)?;
    let signer = Signer::open(root, db)?;
    if let Some(id) = release {
        sign_manifest(db, &signer, id)?;
    }
    sign_pointers(db, &signer, Some(project))
}

pub fn renew(site: &Site) -> Result<()> {
    if !site.read(|db| {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pointers WHERE expires<=?)",
            [now() + TTL / 2],
            |r| r.get::<_, bool>(0),
        )?)
    })? {
        return Ok(());
    }
    site.catalog_change(|db| sign_pointers(db, &Signer::open(&site.store.root, db)?, None))
}
pub fn verify_mirror(
    root: &Path,
    pinned: &Path,
    project: &str,
    requested: &str,
    minimum: i64,
) -> Result<()> {
    let key = parse(&fs::read_to_string(pinned)?)?;
    let safe = |s: &str| !matches!(s, "" | "." | "..") && !s.contains(['/', '\\']);
    if !safe(project) || !safe(requested) {
        return Err(BAD);
    }
    let project_dir = root.join(project);
    let mut expected = None;
    let version = if matches!(requested, "latest" | "preview") {
        let doc = fs::read_to_string(project_dir.join(format!("{requested}.json")))?;
        let sig = fs::read_to_string(project_dir.join(format!("{requested}.json.sig")))?;
        let pointer = verify(&key, &doc, &sig, "pointer")?;
        if pointer["project"] != project
            || pointer["name"] != requested
            || pointer["expires"].as_i64().ok_or(INVALID)? <= now()
            || pointer["sequence"].as_i64().ok_or(INVALID)? < minimum
        {
            return Err(INVALID);
        }
        expected = Some(text(&pointer["manifest_sha256"])?.to_owned());
        println!("sequence {}", pointer["sequence"]);
        text(&pointer["version"])?.to_owned()
    } else {
        if minimum != 0 {
            return Err(BAD);
        }
        requested.to_owned()
    };
    if !safe(&version) {
        return Err(BAD);
    }
    let dir = project_dir.join(&version);
    let doc = fs::read_to_string(dir.join("manifest.json"))?;
    let sig = fs::read_to_string(dir.join("manifest.json.sig"))?;
    let release = verify(&key, &doc, &sig, "manifest")?;
    if release["project"] != project
        || release["version"] != version
        || expected.is_some_and(|d| d != sha(&doc))
    {
        return Err(INVALID);
    }
    use sha2::{Digest, Sha256};
    for f in release["files"].as_array().ok_or(INVALID)? {
        let mut path = dir.clone();
        for part in text(&f["path"])?.split('/') {
            if !safe(part) {
                return Err(BAD);
            }
            path.push(part);
            if path.is_symlink() {
                return Err(BAD);
            }
        }
        let mut file = existing_file(&path)?;
        let mut hash = Sha256::new();
        use std::io::Read;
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
    }
    Ok(())
}
