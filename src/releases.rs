//! The admin and automation endpoints share one immutable release catalog.
use crate::platform::{PlatformField, PlatformInput};
use crate::{
    auth::{Actor, Grant},
    store::*,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post, put},
};
use futures_util::StreamExt;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, path::Path as FsPath, time::Duration};
use tokio::io::AsyncWriteExt;

pub fn routes() -> Router<Site> {
    Router::new()
        .route("/releases", get(list).post(begin))
        .route("/releases/{id}", get(detail).delete(remove))
        .route("/releases/{id}/files/{file}", put(upload))
        .route("/releases/{id}/publish", post(publish))
        .route("/releases/{id}/discard", post(discard))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Item {
    path: String,
    bytes: u64,
    sha256: String,
    #[serde(default, skip_serializing_if = "PlatformField::is_omitted")]
    os: PlatformField,
    #[serde(default, skip_serializing_if = "PlatformField::is_omitted")]
    arch: PlatformField,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    project: Option<String>,
    channel: Option<String>,
    version: String,
    files: Vec<Item>,
}

fn validate(batch: &mut Batch) -> Result<u64> {
    let v = &batch.version;
    let prefix = v.split_once('.').map_or(v.as_str(), |(prefix, _)| prefix);
    if v.is_empty()
        || v.len() > 128
        || prefix.eq_ignore_ascii_case("latest")
        || prefix.eq_ignore_ascii_case("preview")
        || v.starts_with('.')
        || !v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        || batch.files.is_empty()
    {
        return Err(BAD);
    }
    if batch.files.len() > 4096 {
        return Err(LARGE);
    }
    batch.files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut total = 0;
    let mut names = HashSet::new();
    for f in &batch.files {
        if crate::signing::reserved(&f.path)
            || f.path.len() > 1024
            || f.path.contains('\\')
            || f.path.chars().any(char::is_control)
            || f.path
                .split('/')
                .any(|p| p.is_empty() || p.len() > 255 || matches!(p, "." | ".."))
            || !crate::signing::valid_digest(&f.sha256)
        {
            return Err(BAD);
        }
        if !names.insert(f.path.as_str())
            || f.path
                .match_indices('/')
                .any(|(i, _)| names.contains(&f.path[..i]))
        {
            return Err(BAD);
        }
        if f.bytes > 64 * 1024 * 1024 * 1024 {
            return Err(LARGE);
        }
        total += f.bytes;
    }
    Ok(total)
}

fn authorize(db: &Connection, id: &str, grant: &Grant, perm: &str) -> Result<String> {
    let (project, owner, status): (String, String, String) = db.query_row(
        "SELECT project,owner,status FROM releases WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if grant.project.as_ref().is_some_and(|p| p != &project) {
        return Err(MISSING);
    }
    if grant.project.is_some()
        && grant.owner != owner
        && (status == "pending" || matches!(perm, "upload" | "publish"))
    {
        return Err(DENIED);
    }
    if !(perm == "read" && grant.owner == owner) {
        grant.require(perm)?
    }
    if matches!(perm, "upload" | "publish")
        && !db.query_row(
            "SELECT enabled
            FROM projects WHERE slug=?",
            [&project],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(DENIED);
    }
    Ok(status)
}
fn result(db: &Connection, id: &str) -> Result<Value> {
    let mut r = rows(
        db,
        "SELECT id,project,version,status,channel,keep,created,updated FROM releases WHERE id=?",
        [id],
    )?
    .pop()
    .ok_or(MISSING)?;
    r["signing_key"] = crate::signing::public_key(db)?;
    if r["status"] == "published" {
        r["url"] = json!(format!(
            "/{}/{}/",
            r["project"].as_str().ok_or(INTERNAL)?,
            r["version"].as_str().ok_or(INTERNAL)?
        ))
    }
    r["files"] = rows(
        db,
        "SELECT id,path,bytes,sha256,ready,os,arch FROM files WHERE release=? ORDER BY path",
        [id],
    )?
    .into();
    Ok(r)
}

#[derive(Deserialize)]
struct ListFilter {
    project: Option<String>,
}

async fn list(
    State(s): State<Site>,
    a: Actor,
    axum::extract::Query(filter): axum::extract::Query<ListFilter>,
) -> Reply {
    a.query(&s, |db| {
        let grant = a.grant(db)?;
        grant.require("read")?;
        // Keep a direct project predicate so SQLite can use the release index.
        // An API key always stays scoped to its own project and pending batches.
        let mut sql = String::from(
            "SELECT r.id,r.project,r.version,r.status,r.channel,r.keep,r.created,r.updated,
                    count(f.id) files,coalesce(sum(f.bytes),0) bytes
             FROM releases r LEFT JOIN files f ON f.release=r.id ",
        );
        let mut args = Vec::new();
        if let Some(project) = &grant.project {
            if filter
                .project
                .as_ref()
                .is_some_and(|requested| requested != project)
            {
                return Err(DENIED);
            }
            sql.push_str("WHERE r.project=? AND (r.status!='pending' OR r.owner=?) ");
            args.extend([project, &grant.owner]);
        } else if let Some(project) = &filter.project {
            sql.push_str("WHERE r.project=? ");
            args.push(project);
        }
        sql.push_str("GROUP BY r.id ORDER BY r.updated DESC, r.id DESC");
        Ok(Json(
            rows(db, &sql, rusqlite::params_from_iter(args))?.into(),
        ))
    })
}
async fn detail(State(s): State<Site>, a: Actor, Path(id): Path<String>) -> Reply {
    a.query(&s, |db| {
        authorize(db, &id, &a.grant(db)?, "read")?;
        Ok(Json(result(db, &id)?))
    })
}
// The API accepts a JSON object only. A positional array must not reset overrides.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformEdit {
    #[serde(flatten)]
    input: PlatformInput,
}

pub async fn set_platform(
    State(s): State<Site>,
    actor: Actor,
    Path((id, file)): Path<(String, String)>,
    Json(PlatformEdit { input }): Json<PlatformEdit>,
) -> Reply {
    let (changed, batch) = s.db(|db| {
        let grant = actor.grant(db)?;
        if grant.project.is_some() {
            return Err(DENIED);
        }
        let (path, status): (String, String) = db.query_row(
            "SELECT f.path,r.status FROM files f JOIN releases r ON f.release=r.id
             WHERE r.id=? AND f.id=?",
            params![id, file],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if status != "published" {
            return Err(CONFLICT);
        }
        let (os, arch) = input.resolve(&path)?;
        let changed = db.execute(
            "UPDATE files SET os=?1,arch=?2 WHERE id=?3 AND (os IS NOT ?1 OR arch IS NOT ?2)",
            params![os, arch, file],
        )? != 0;
        if changed {
            event(
                db,
                &grant.owner,
                "platform_changed",
                &format!("{id}/{file}"),
            )?;
        }
        Ok((changed, result(db, &id)?))
    })?;
    if changed {
        s.refresh_catalog()?;
    }
    Ok(Json(batch))
}

async fn begin(
    State(s): State<Site>,
    a: Actor,
    Json(mut b): Json<Batch>,
) -> Result<(StatusCode, Json<Value>)> {
    let total = validate(&mut b)?;
    let channel = b
        .channel
        .as_deref()
        .unwrap_or_else(|| crate::versions::infer(&b.version));
    crate::versions::valid_channel(channel)?;
    let platforms: Vec<_> = b
        .files
        .iter()
        .map(|f| PlatformInput::resolve_fields(&f.path, &f.os, &f.arch))
        .collect::<Result<_>>()?;
    let digest = sha(serde_json::to_vec(&b.files).map_err(|_| INTERNAL)?);
    let (status, batch, pending) = s.db(|db| {
        let g = a.grant(db)?;
        g.require("upload")?;
        let project = match (&g.project, &b.project) {
            (None, Some(p)) | (Some(p), None) => p,
            _ => return Err(BAD),
        };
        if !db.query_row(
            "SELECT enabled
            FROM projects WHERE slug=?",
            [project],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(DENIED);
        }
        let existing: Option<(String, String, String, String)> = db
            .query_row(
                "SELECT id,owner,manifest,status
            FROM releases WHERE project=? AND version=?",
                params![project, b.version],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((id, owner, manifest, status)) = existing {
            if owner == g.owner && status == "pending" && manifest != digest {
                return Ok((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "pending_manifest_conflict", "pending_id": id
                    })),
                    None,
                ));
            }
            if owner != g.owner || manifest != digest || status == "removed" {
                return Err(CONFLICT);
            }
            let batch=result(db,&id)?;
            if b.channel.is_some() && batch["channel"]!=channel {return Err(CONFLICT);}
            let pending = if status == "pending" {
                touch_pending(db, &id)?;
                Some(id)
            } else { None };
            return Ok((StatusCode::OK, Json(batch), pending));
        }
        crate::quota::check(db,project,total,None)?;
        let reserved: i64 = db.query_row(
            "SELECT coalesce(sum(f.bytes),0)
            FROM files f JOIN releases r ON r.id=f.release WHERE r.status='pending' AND f.ready=0",
            [],
            |r| r.get(0),
        )?;
        if fs2::available_space(&s.store.root)?
            < (reserved as u64)
                .saturating_add(total)
                .saturating_add(1048576)
        {
            return Err(Error(
                StatusCode::INSUFFICIENT_STORAGE,
                "insufficient storage",
            ));
        }
        let id = token()?;
        db.execute(
            "INSERT INTO releases(id,project,version,owner,manifest,status,created,updated,channel) VALUES(?,?,?,?,?,'pending',?,?,?)",
            params![id, project, b.version, g.owner, digest, now(), now(),channel],
        )?;
        {
            let mut st =
                db.prepare("INSERT INTO files(id,release,path,bytes,sha256,os,arch) VALUES(?,?,?,?,?,?,?)")?;
            for (item,(os,arch)) in b.files.iter().zip(&platforms) {
                st.execute(params![
                    token()?,
                    id,
                    item.path,
                    item.bytes as i64,
                    item.sha256,os,arch
                ])?;
            }
        }
        event(db, &g.owner, "staged", &format!("{project}/{}", b.version))?;
        Ok((StatusCode::CREATED, Json(result(db, &id)?), Some(id)))
    })?;
    if let Some(id) = pending {
        // A retry can repair an interrupted mkdir, but never recreate a directory
        // after discard or after the rename preceding the publication commit.
        let _guard = s.batches.acquire(&id).await?;
        let still_pending = s.read(|db| {
            Ok(db.query_row(
                "SELECT status='pending' FROM releases WHERE id=?",
                [&id],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if still_pending && !s.store.root.join("releases").join(&id).try_exists()? {
            let staging = s.store.root.join("staging");
            directory(&staging.join(&id))?;
            sync_dir(&staging)?;
        }
    }
    Ok((status, batch))
}

// Refresh old batches before streaming or verifying so online cleanup cannot
// expire a resumed operation while its files are outside the transaction.
fn touch_pending(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "UPDATE releases SET updated=?1 WHERE id=?2 AND status='pending' AND updated<?1-3600",
        params![now(), id],
    )?;
    Ok(())
}

// Only active uploads occupy entries. None groups administrator uploads under
// the site-wide limit, while each project key has its own smaller limit.
#[derive(Default)]
pub struct UploadSlots(std::sync::Mutex<std::collections::HashMap<Option<String>, usize>>);
struct UploadPermit<'a> {
    slots: &'a UploadSlots,
    key: Option<String>,
}
impl UploadSlots {
    fn enter(&self, grant: Grant) -> Result<UploadPermit<'_>> {
        let key = grant.project.map(|_| grant.owner);
        let mut counts = self.0.lock().map_err(|_| INTERNAL)?;
        if counts.values().sum::<usize>() >= 16
            || (key.is_some() && counts.get(&key).copied().unwrap_or(0) >= 4)
        {
            return Err(BUSY);
        }
        *counts.entry(key.clone()).or_default() += 1;
        Ok(UploadPermit { slots: self, key })
    }
}
impl Drop for UploadPermit<'_> {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.slots.0.lock()
            && let Some(n) = counts.get_mut(&self.key)
        {
            *n -= 1;
            if *n == 0 {
                counts.remove(&self.key);
            }
        }
    }
}

async fn upload(
    State(s): State<Site>,
    a: Actor,
    Path((id, file)): Path<(String, String)>,
    body: Body,
) -> Reply {
    let slot = s.db(|db| {
        let grant = a.grant(db)?;
        if authorize(db, &id, &grant, "upload")? != "pending" {
            return Err(CONFLICT);
        }
        let (expected, digest, ready): (u64, String, bool) = db.query_row(
            "SELECT bytes,sha256,ready FROM files WHERE id=? AND release=?",
            params![file, id],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?)),
        )?;
        touch_pending(db, &id)?;
        if ready {
            return Ok(None);
        }
        Ok(Some((expected, digest, s.uploads.enter(grant)?)))
    })?;
    let Some((expected, digest, _permit)) = slot else {
        return Ok(Json(json!({"ready":true})));
    };
    let tmp = tempfile::NamedTempFile::new_in(s.store.root.join("uploads"))?;
    receive(&tmp, body, expected, &digest).await?;
    s.db(|db| {
        if authorize(db, &id, &a.grant(db)?, "upload")? != "pending" {
            return Err(CONFLICT);
        }
        if db.execute("UPDATE files SET ready=1 WHERE id=? AND ready=0", [&file])? == 1 {
            let dir = s.store.root.join("staging").join(&id);
            if !dir.symlink_metadata()?.is_dir() {
                return Err(BAD);
            }
            tmp.persist(dir.join(file)).map_err(|_| INTERNAL)?;
            sync_dir(&dir)?;
            db.execute(
                "UPDATE releases SET updated=? WHERE id=?",
                params![now(), id],
            )?;
        }
        Ok(Json(json!({"ready":true})))
    })
}

fn upload_limit(bytes: u64) -> Duration {
    Duration::from_secs((300 + bytes.div_ceil(512 * 1024)).min(6 * 3600))
}

#[tokio::test(start_paused = true)]
async fn upload_deadline_stops_a_stream_even_when_chunks_keep_arriving() {
    assert_eq!(
        upload_limit(64 * 1024 * 1024 * 1024),
        Duration::from_secs(6 * 3600)
    );
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let body = Body::from_stream(async_stream::stream! {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            yield Ok::<_,std::io::Error>(axum::body::Bytes::from_static(b"a"));
        }
    });
    let error = receive(&tmp, body, 100, "").await.unwrap_err();
    assert_eq!(error.0, StatusCode::REQUEST_TIMEOUT);
    assert_eq!(error.1, "upload deadline exceeded");
}

async fn receive(
    tmp: &tempfile::NamedTempFile,
    body: Body,
    expected: u64,
    digest: &str,
) -> Result<()> {
    tokio::time::timeout(upload_limit(expected), async {
        let mut out = tokio::fs::File::from_std(tmp.reopen()?);
        let mut stream = body.into_data_stream();
        let mut count = 0;
        let mut hash = Sha256::new();
        while let Some(piece) = tokio::time::timeout(Duration::from_secs(60), stream.next())
            .await
            .map_err(|_| Error(StatusCode::REQUEST_TIMEOUT, "upload timed out"))?
        {
            let piece = piece.map_err(|_| BAD)?;
            count += piece.len() as u64;
            if count > expected {
                return Err(LARGE);
            }
            hash.update(&piece);
            out.write_all(&piece).await?;
        }
        if count != expected || hex(&hash.finalize()) != digest {
            return Err(Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "file integrity check failed",
            ));
        }
        out.flush().await?;
        out.sync_all().await?;
        Ok(())
    })
    .await
    .map_err(|_| Error(StatusCode::REQUEST_TIMEOUT, "upload deadline exceeded"))?
}

pub fn sync_dir(dir: &FsPath) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
pub fn verify_dir(dir: &FsPath, files: &[(String, u64, String)]) -> Result<()> {
    if !dir.symlink_metadata()?.is_dir()
        || files.is_empty()
        || fs::read_dir(dir)?.count() != files.len()
    {
        return Err(CONFLICT);
    }
    for (file, size, digest) in files {
        let mut source = existing_file(&dir.join(file))?;
        let mut hash = Sha256::new();
        let length = source.metadata()?.len();
        use std::io::Read;
        let mut buf = [0u8; 65536];
        loop {
            let n = source.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        if length != *size || hex(&hash.finalize()) != *digest {
            return Err(CONFLICT);
        }
    }
    Ok(())
}
pub fn expected(db: &Connection, id: &str) -> Result<Vec<(String, u64, String)>> {
    let mut query = db.prepare("SELECT id,bytes,sha256 FROM files WHERE release=? AND ready=1")?;
    Ok(query
        .query_map([id], |r| {
            Ok((r.get(0)?, r.get::<_, i64>(1)? as u64, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

// Only active batches retain locks. Unrelated uploads and publications can proceed.
#[derive(Default)]
pub struct BatchLocks(
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>,
);
impl BatchLocks {
    // After a release row is deleted, only operations that already held
    // this lock could still create or move its directory.
    pub fn active(&self, id: &str) -> Result<bool> {
        Ok(self
            .0
            .lock()
            .map_err(|_| INTERNAL)?
            .get(id)
            .is_some_and(|lock| lock.strong_count() > 0))
    }

    async fn acquire(&self, id: &str) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        use std::sync::{Arc, Weak};
        let lock = {
            let mut map = self.0.lock().map_err(|_| INTERNAL)?;
            map.retain(|_, lock| lock.strong_count() != 0);
            match map.get(id).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(tokio::sync::Mutex::new(()));
                    map.insert(id.to_owned(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        Ok(lock.lock_owned().await)
    }
}

async fn publish(State(s): State<Site>, a: Actor, Path(id): Path<String>) -> Reply {
    let guard = s.batches.acquire(&id).await?;
    let files = s.db(|db| {
        match authorize(db, &id, &a.grant(db)?, "publish")?.as_str() {
            "published" => return Ok(None),
            "pending" => (),
            _ => return Err(CONFLICT),
        }
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE release=? AND ready=0)",
            [&id],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(CONFLICT);
        }
        touch_pending(db, &id)?;
        Ok(Some((
            expected(db, &id)?,
            crate::signing::public_bytes(db)?,
        )))
    })?;
    let _guard = if let Some((files, public)) = files {
        let root = s.store.root.clone();
        let batch = id.clone();
        // The blocking worker retains the lock even if the HTTP request is cancelled.
        let (held, signed) = tokio::task::spawn_blocking(move || -> Result<_> {
            let src = root.join("staging").join(&batch);
            let dest = root.join("releases").join(&batch);
            if src.try_exists()? {
                if dest.try_exists()? {
                    return Err(CONFLICT);
                }
                verify_dir(&src, &files)?;
                fs::rename(&src, &dest)?;
            } else {
                // Resume after a crash between the rename and the commit.
                verify_dir(&dest, &files)?;
            }
            sync_dir(&root.join("releases"))?;
            sync_dir(&root.join("staging"))?;
            let signer = crate::signing::Signer::open(&root, &public)?;
            Ok((guard, signer.sign_files(files)?))
        })
        .await
        .map_err(|_| INTERNAL)??;
        s.catalog_change(|db| {
            let g = a.grant(db)?;
            if authorize(db, &id, &g, "publish")? != "pending" {
                return Err(CONFLICT);
            }
            let project:String=db.query_row("SELECT project FROM releases WHERE id=?",[&id],|r|r.get(0))?;
            crate::quota::check(db,&project,0,Some(&g.owner))?;
            let url: String = db.query_row(
                "UPDATE releases SET status='published',updated=?1,
                    published_order=(SELECT coalesce(max(published_order),0)+1 FROM releases WHERE project=?3)
                    WHERE id=?2 AND status='pending'
                 RETURNING '/' || project || '/' || version || '/'",
                params![now(), id,project],
                |r| r.get(0),
            )?;
            crate::signing::save(db,&id,&signed)?;
            crate::versions::recalculate(db,&project)?;
            event(db, &g.owner, "published", &url)
        })?;
        held
    } else {
        guard
    };
    s.read(|db| Ok(Json(result(db, &id)?)))
}

async fn discard(State(s): State<Site>, a: Actor, Path(id): Path<String>) -> Reply {
    let _guard = s.batches.acquire(&id).await?;
    s.db(|db| {
        let g = a.grant(db)?;
        g.require("upload")?;
        // Pending details are private to the originating key and administrators.
        if authorize(db, &id, &g, "read")? != "pending" {
            return Err(CONFLICT);
        }
        if db.execute(
            "DELETE FROM releases WHERE id=? AND status='pending'",
            [&id],
        )? != 1
        {
            return Err(CONFLICT);
        }
        event(db, &g.owner, "discarded", &id)
    })?;
    // Only reclaim files after commit. A crash or I/O failure can be retried by cleanup.
    let root = s.store.root.clone();
    let cleanup_pending = !matches!(
        tokio::task::spawn_blocking(move || crate::ops::remove_batch_files(&root, &id)).await,
        Ok(Ok(()))
    );
    Ok(Json(json!({"ok":true, "cleanup_pending":cleanup_pending})))
}

async fn remove(State(s): State<Site>, a: Actor, Path(id): Path<String>) -> Reply {
    let _guard = s.batches.acquire(&id).await?;
    s.catalog_change(|db| {
        let g = a.grant(db)?;
        if authorize(db, &id, &g, "delete")? == "pending" {
            return Err(Error(
                StatusCode::CONFLICT,
                "use discard for pending releases",
            ));
        }
        db.execute(
            "UPDATE releases SET status='removed',purge=1,updated=? WHERE id=?",
            params![now(), id],
        )?;
        let project: String =
            db.query_row("SELECT project FROM releases WHERE id=?", [&id], |r| {
                r.get(0)
            })?;
        crate::versions::recalculate(db, &project)?;
        event(db, &g.owner, "removed", &id)?;
        Ok(Json(json!({"ok":true})))
    })
}
