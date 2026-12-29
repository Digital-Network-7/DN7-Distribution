//! Signed platform selections. Public requests only look up immutable bytes.
use crate::{platform, public::encode, signing::Signer, store::*};
use axum::{body::Bytes, extract::Query, http::Uri};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

struct Record {
    expires: Option<i64>,
    document: Bytes,
    signature: Bytes,
}
#[derive(Default)]
pub(crate) struct Index(HashMap<String, Record>);

fn index_key(project: &str, target: &str, os: &str, arch: &str) -> String {
    format!("{project}/{target}/{os}/{arch}")
}

// A new public origin changes the signed URLs. Remove stale responses before
// the initial snapshot. The normal renewal path also handles retries.
pub(crate) fn invalidate_old_origin(store: &Store, origin: &str) -> Result<()> {
    let mut db = store.conn.lock().map_err(|_| INTERNAL)?;
    let tx = db.transaction()?;
    let fixed = tx.execute(
        "DELETE FROM manifest_filters WHERE instr(json_extract(document,'$.manifest_url'),?1 || '/')<>1",
        [origin],
    )?;
    let dynamic = tx.execute(
        "DELETE FROM resolutions WHERE instr(json_extract(document,'$.manifest_url'),?1 || '/')<>1",
        [origin],
    )?;
    if fixed + dynamic > 0 {
        tx.execute("UPDATE pointers SET expires=0", [])?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn load(db: &Connection) -> Result<Index> {
    let mut index = Index::default();
    let mut q = db.prepare(
        "SELECT t.project,t.track,t.os,t.arch,t.expires,t.document,t.signature
        FROM resolutions t JOIN projects p ON p.slug=t.project
        JOIN releases r ON r.project=t.project AND r.version=t.version
        WHERE p.enabled=1 AND r.status='published'
        UNION ALL
        SELECT r.project,r.version,t.os,t.arch,NULL,t.document,t.signature
        FROM manifest_filters t JOIN releases r ON r.id=t.release
        JOIN projects p ON p.slug=r.project WHERE p.enabled=1 AND r.status='published'",
    )?;
    let mut cursor = q.query([])?;
    while let Some(row) = cursor.next()? {
        let field = |i: usize| row.get_ref(i)?.as_str().map_err(|_| INTERNAL);
        let key = index_key(field(0)?, field(1)?, field(2)?, field(3)?);
        index.0.insert(
            key,
            Record {
                expires: row.get(4)?,
                document: row.get::<_, String>(5)?.into(),
                signature: row.get::<_, String>(6)?.into(),
            },
        );
    }
    Ok(index)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selector {
    os: Option<String>,
    arch: Option<String>,
}

impl Index {
    pub(crate) fn select(
        &self,
        project: &str,
        target: &str,
        file: &str,
        uri: &Uri,
    ) -> Result<Bytes> {
        let Query(sel) = Query::<Selector>::try_from_uri(uri).map_err(|_| BAD)?;
        if (sel.os.is_none() && sel.arch.is_none())
            || sel.os.as_deref().is_some_and(|s| !platform::valid_os(s))
            || sel
                .arch
                .as_deref()
                .is_some_and(|s| !platform::valid_arch(s))
        {
            return Err(BAD);
        }
        let key = index_key(
            project,
            target,
            &sel.os.unwrap_or_default(),
            &sel.arch.unwrap_or_default(),
        );
        let record = self
            .0
            .get(&key)
            .filter(|r| r.expires.is_none_or(|t| t > now()))
            .ok_or(MISSING)?;
        Ok(if file.ends_with(".sig") {
            &record.signature
        } else {
            &record.document
        }
        .clone())
    }
}

// A file participates in at most three selections. Derive them from the full
// manifest, retaining its path order and explicit nulls for unknown attributes.
fn sign_filters(
    db: &Connection,
    key: &Signer,
    origin: &str,
    id: &str,
    doc: &str,
    digest: &str,
) -> Result<()> {
    let manifest: Value = serde_json::from_str(doc).map_err(|_| INTERNAL)?;
    let project = manifest["project"].as_str().ok_or(INTERNAL)?;
    let version = manifest["version"].as_str().ok_or(INTERNAL)?;
    let base = format!("{origin}/{project}/{}/", encode(version));
    let mut groups: HashMap<(&str, &str), Vec<Value>> = HashMap::new();
    for file in manifest["files"].as_array().ok_or(INTERNAL)? {
        let path = file["path"].as_str().ok_or(INTERNAL)?;
        let encoded = path.split('/').map(encode).collect::<Vec<_>>().join("/");
        let mut item = file.clone();
        item["url"] = json!(format!("{base}{encoded}"));
        let os = file["os"].as_str();
        let arch = file["arch"].as_str();
        if let Some(os) = os {
            groups.entry((os, "")).or_default().push(item.clone());
        }
        if let Some(arch) = arch {
            groups.entry(("", arch)).or_default().push(item.clone());
        }
        if let (Some(os), Some(arch)) = (os, arch) {
            groups.entry((os, arch)).or_default().push(item);
        }
    }
    let mut insert = db.prepare(
        "INSERT INTO manifest_filters(release,os,arch,document,signature) VALUES(?,?,?,?,?)",
    )?;
    for ((os, arch), files) in groups {
        let (body, sig) = key.sign(json!({
            "type":"filtered_manifest","project":project,"version":version,
            "channel":manifest["channel"],"published_at":manifest["published_at"],
            "os":(!os.is_empty()).then_some(os),"arch":(!arch.is_empty()).then_some(arch),
            "manifest_sha256":digest,"manifest_url":format!("{base}manifest.json"),"files":files
        }));
        insert.execute(params![id, os, arch, body, sig])?;
    }
    Ok(())
}

// Publication, edits, migrations and changes of origin invalidate entire groups
// atomically. Routine renewals need only sign the moving pointers.
fn fill_missing(db: &Connection, key: &Signer, project: &str, origin: &str) -> Result<()> {
    let mut st=db.prepare(
        "SELECT r.id,m.document,m.digest FROM releases r JOIN manifests m ON m.release=r.id
         WHERE r.project=? AND r.status='published'
           AND NOT EXISTS (SELECT 1 FROM manifest_filters t WHERE t.release=r.id)
           AND EXISTS (SELECT 1 FROM files f WHERE f.release=r.id AND (f.os IS NOT NULL OR f.arch IS NOT NULL))")?;
    let mut cursor = st.query([project])?;
    while let Some(row) = cursor.next()? {
        let field = |i: usize| row.get_ref(i)?.as_str().map_err(|_| INTERNAL);
        sign_filters(db, key, origin, field(0)?, field(1)?, field(2)?)?;
    }
    Ok(())
}

pub(crate) fn rebuild(db: &Connection, key: &Signer, project: &str, origin: &str) -> Result<()> {
    fill_missing(db, key, project, origin)?;
    let versions = crate::versions::candidates(db, project)?;
    db.execute("DELETE FROM resolutions WHERE project=?", [project])?;
    let pointers = rows(
        db,
        "SELECT name,locked,target,sequence,expires FROM pointers WHERE project=? AND target IS NOT NULL",
        [project],
    )?;
    let mut st = db.prepare(
        "INSERT INTO resolutions(project,track,os,arch,version,expires,document,signature)
                VALUES(?,?,?,?,?,?,?,?)",
    )?;
    // Load JSON only for the first compatible version of each selection.
    let mut available: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut pairs = db.prepare(
        "SELECT r.version,t.os,t.arch FROM releases r JOIN manifest_filters t ON t.release=r.id
         WHERE r.project=? AND r.status='published' AND r.channel!='none'",
    )?;
    let mut cursor = pairs.query([project])?;
    while let Some(row) = cursor.next()? {
        available
            .entry(row.get(0)?)
            .or_default()
            .push((row.get(1)?, row.get(2)?));
    }
    let mut query = db.prepare(
        "SELECT t.document FROM releases r JOIN manifest_filters t ON t.release=r.id
         WHERE r.project=? AND r.version=? AND t.os=? AND t.arch=?",
    )?;
    for pointer in &pointers {
        let name = pointer["name"].as_str().ok_or(INTERNAL)?;
        let expires = pointer["expires"].as_i64().ok_or(INTERNAL)?;
        let mut seen = HashSet::new();
        for candidate in &versions {
            let v = &candidate.version;
            if (name == "latest" && !candidate.stable)
                || (!pointer["locked"].is_null() && pointer["target"] != *v)
            {
                continue;
            }
            let Some(platforms) = available.get(v) else {
                continue;
            };
            for (os, arch) in platforms {
                if !seen.insert((os, arch)) {
                    continue;
                }
                let fixed: String = query.query_row(params![project, v, os, arch], |r| r.get(0))?;
                let mut body: Value = serde_json::from_str(&fixed).map_err(|_| INTERNAL)?;
                body.as_object_mut().ok_or(INTERNAL)?.remove("published_at");
                body["type"] = json!("resolution");
                body["name"] = json!(name);
                body["sequence"] = pointer["sequence"].clone();
                body["expires"] = json!(expires);
                let (doc, sig) = key.sign(body);
                st.execute(params![project, name, os, arch, v, expires, doc, sig])?;
            }
        }
    }
    Ok(())
}
