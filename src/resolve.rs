//! Precomputed, signed per-platform update records. No per-request database or signing work.
use crate::{platform, public::encode, signing::Signer, store::*};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::header,
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};

pub(crate) struct Record {
    expires: i64,
    document: Bytes,
    signature: Bytes,
}
pub(crate) type Index = HashMap<String, Record>;

fn index_key(project: &str, track: &str, os: &str, arch: &str) -> String {
    format!("{project}/{track}/{os}/{arch}")
}

// Origin changes invalidate the signed URLs even if a record is still fresh.
// Do this before the first snapshot. Normal startup renewal will sign new URLs.
pub(crate) fn invalidate_old_origin(store: &Store, origin: &str) -> Result<()> {
    let mut db = store.conn.lock().map_err(|_| INTERNAL)?;
    let tx = db.transaction()?;
    let stale = tx.execute(
        "DELETE FROM resolutions WHERE instr(json_extract(document,'$.manifest_url'),?1 || '/')<>1",
        [origin],
    )?;
    if stale > 0 {
        tx.execute("UPDATE pointers SET expires=0", [])?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn load(db: &Connection) -> Result<Index> {
    let mut index = Index::new();
    let mut q = db.prepare(
        "SELECT t.project,t.track,t.os,t.arch,t.expires,t.document,t.signature
        FROM resolutions t JOIN projects p ON p.slug=t.project
        JOIN releases r ON r.project=t.project AND r.version=t.version
        WHERE p.enabled=1 AND r.status='published'",
    )?;
    let mut cursor = q.query([])?;
    while let Some(row) = cursor.next()? {
        let key = index_key(
            row.get_ref(0)?.as_str().map_err(|_| INTERNAL)?,
            row.get_ref(1)?.as_str().map_err(|_| INTERNAL)?,
            row.get_ref(2)?.as_str().map_err(|_| INTERNAL)?,
            row.get_ref(3)?.as_str().map_err(|_| INTERNAL)?,
        );
        index.insert(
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
pub(crate) struct Selector {
    os: String,
    arch: String,
    track: Option<String>,
}

pub(crate) async fn answer(
    State(site): State<Site>,
    Path(project): Path<String>,
    Query(sel): Query<Selector>,
    uri: axum::http::Uri,
) -> Result<Response> {
    let track = sel.track.as_deref().unwrap_or("latest");
    if !matches!(track, "latest" | "preview")
        || !platform::valid_os(&sel.os)
        || !platform::valid_arch(&sel.arch)
    {
        return Err(BAD);
    }
    let snapshot = site.catalog.load();
    let record = snapshot
        .as_ref()
        .ok_or(INTERNAL)?
        .resolutions
        .get(&index_key(&project, track, &sel.os, &sel.arch))
        .filter(|r| r.expires > now())
        .ok_or(MISSING)?;
    let bytes = if uri.path().ends_with(".sig") {
        &record.signature
    } else {
        &record.document
    };
    Ok(([(header::CONTENT_TYPE, "application/json")], bytes.clone()).into_response())
}

// Reuse the sequence and expiration of the corresponding project pointer. A platform
// which disappears and later returns must never start at a lower sequence.
pub(crate) fn rebuild(db: &Connection, key: &Signer, project: &str, origin: &str) -> Result<()> {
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
    // Read each available tuple once. Only load hashes and encode URLs for
    // selected releases, even if the project has years of archived binaries.
    let mut available: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut pairs = db.prepare(
        "SELECT DISTINCT r.version,f.os,f.arch
         FROM releases r JOIN files f ON f.release=r.id
         WHERE r.project=? AND r.status='published' AND r.channel!='none'
           AND f.os IS NOT NULL AND f.arch IS NOT NULL AND f.ready=1",
    )?;
    let mut cursor = pairs.query([project])?;
    while let Some(row) = cursor.next()? {
        available
            .entry(row.get(0)?)
            .or_default()
            .push((row.get(1)?, row.get(2)?));
    }
    let mut query = db.prepare(
        "SELECT f.path,f.bytes,f.sha256,m.digest
         FROM releases r JOIN files f ON f.release=r.id JOIN manifests m ON m.release=r.id
         WHERE r.project=? AND r.version=? AND f.os=? AND f.arch=? AND f.ready=1 ORDER BY f.path",
    )?;
    for pointer in &pointers {
        let track = pointer["name"].as_str().ok_or(INTERNAL)?;
        let expires = pointer["expires"].as_i64().ok_or(INTERNAL)?;
        let mut seen = HashSet::new();
        for candidate in &versions {
            let v = &candidate.version;
            if (track == "latest" && !candidate.stable)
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
                let base = format!("{origin}/{project}/{}/", encode(v));
                let mut items = Vec::new();
                let mut files = query.query(params![project, v, os, arch])?;
                let mut digest = None;
                while let Some(f) = files.next()? {
                    let path: String = f.get(0)?;
                    let encoded = path.split('/').map(encode).collect::<Vec<_>>().join("/");
                    items.push(json!({
                        "path":path, "bytes":f.get::<_,i64>(1)?, "sha256":f.get::<_,String>(2)?,
                        "url":format!("{base}{encoded}")
                    }));
                    if digest.is_none() {
                        digest = Some(f.get::<_, String>(3)?);
                    }
                }
                let body = json!({
                    "type":"resolution", "project":project, "version":v,
                    "channel":if candidate.stable {"stable"} else {"preview"},
                    "track":track, "os":os, "arch":arch, "files":items,
                    "sequence":pointer["sequence"], "expires":expires,
                    "manifest_sha256":digest.ok_or(INTERNAL)?, "manifest_url":format!("{base}manifest.json")
                });
                let (doc, sig) = key.sign(body);
                st.execute(params![project, track, os, arch, v, expires, doc, sig])?;
            }
        }
    }
    Ok(())
}
