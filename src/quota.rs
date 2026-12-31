//! Plan whole-version reclamation against one catalog transaction.
use crate::{
    store::*,
    versions::{recalculate, semver},
};
use axum::{
    Json,
    extract::{Path, State},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize)]
struct Victim {
    id: String,
    version: String,
    bytes: i64,
    #[serde(skip)]
    priority: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    limit_bytes: i64,
    policy: String,
    confirm: Option<String>,
}

fn plan(
    db: &Connection,
    project: &str,
    limit: i64,
    policy: &str,
    extra: i64,
) -> Result<Vec<Victim>> {
    if limit == 0 {
        return Ok(vec![]);
    }
    let used: i64 = db.query_row(
        "SELECT coalesce(sum(f.bytes),0) FROM files f JOIN releases r ON r.id=f.release
        WHERE r.project=? AND r.status!='removed'",
        [project],
        |r| r.get(0),
    )?;
    let mut over = used.checked_add(extra).ok_or(LARGE)? - limit;
    if over <= 0 {
        return Ok(vec![]);
    }
    if policy != "auto" || extra > limit {
        return Err(LARGE);
    }
    let preview: Option<String> = db.query_row(
        "SELECT (SELECT target FROM pointers WHERE project=? AND name='preview')",
        [project],
        |r| r.get(0),
    )?;
    let ceiling = preview.as_deref().and_then(semver);
    let mut q=db.prepare("SELECT r.id,r.version,r.channel,sum(f.bytes)
        FROM releases r JOIN files f ON f.release=r.id
        WHERE r.project=?1 AND r.status='published' AND r.keep=0
          AND NOT EXISTS(SELECT 1 FROM pointers p WHERE p.project=?1 AND (p.target=r.version OR p.locked=r.version))
          AND r.id!=(SELECT id FROM releases WHERE project=?1 AND status='published' ORDER BY published_order DESC LIMIT 1)
        GROUP BY r.id ORDER BY r.published_order")?;
    let mut list = Vec::new();
    let mut cursor = q.query([project])?;
    while let Some(r) = cursor.next()? {
        let version: String = r.get(1)?;
        let priority = match r.get::<_, String>(2)?.as_str() {
            "preview"
                if semver(&version)
                    .zip(ceiling.as_ref())
                    .is_some_and(|(v, p)| v.cmp_precedence(p).is_lt()) =>
            {
                0
            }
            "none" => 1,
            "stable" => 2,
            _ => continue,
        };
        let bytes = r.get(3)?;
        if bytes > 0 {
            list.push(Victim {
                id: r.get(0)?,
                version,
                bytes,
                priority,
            });
        }
    }
    // Stable grouping preserves the query's published_order within each tier.
    list.sort_by_key(|item| item.priority);
    for i in 0..list.len() {
        over -= list[i].bytes;
        if over <= 0 {
            list.truncate(i + 1);
            return Ok(list);
        }
    }
    Err(LARGE)
}
fn erase(db: &Connection, project: &str, items: &[Victim], actor: &str) -> Result<()> {
    for item in items {
        if db.execute(
            "UPDATE releases SET status='removed',updated=?,purge=1
            WHERE id=? AND status='published' AND keep=0",
            params![now(), item.id],
        )? != 1
        {
            return Err(CONFLICT);
        }
        event(
            db,
            actor,
            "quota_removed",
            &format!("{project}/{}", item.version),
        )?;
    }
    Ok(())
}

pub fn check(db: &Connection, project: &str, extra: u64, actor: Option<&str>) -> Result<()> {
    let (limit, policy): (i64, String) = db.query_row(
        "SELECT limit_bytes,policy FROM projects WHERE slug=?",
        [project],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let items = plan(db, project, limit, &policy, extra as i64)?;
    if let Some(actor) = actor {
        erase(db, project, &items, actor)?;
    }
    Ok(())
}

pub async fn storage(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Path(project): Path<String>,
    Json(input): Json<Limit>,
) -> Reply {
    let Limit {
        limit_bytes,
        policy,
        confirm,
    } = input;
    if !(0..=9_007_199_254_740_991).contains(&limit_bytes)
        || !matches!(policy.as_str(), "auto" | "reject")
    {
        return Err(BAD);
    }
    let result = s.db(|db| {
        admin.check(db)?;
        let (old, mode): (i64, String) = db.query_row(
            "SELECT limit_bytes,policy FROM projects WHERE slug=?",
            [&project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // Reject is enforced at begin and publish. Lowering its limit never evicts.
        let victims = if policy == "reject" {
            vec![]
        } else {
            match plan(db, &project, limit_bytes, &policy, 0) {
                Err(e) if confirm.is_some() && e.0 == LARGE.0 => return Err(CONFLICT),
                other => other?,
            }
        };
        let token = sha(
            serde_json::to_vec(&(&project, old, mode, limit_bytes, &policy, &victims))
                .map_err(|_| INTERNAL)?,
        );
        let Some(confirmation) = confirm else {
            return Ok(json!({"confirm":token,"remove":victims}));
        };
        if token != confirmation {
            return Err(CONFLICT);
        }
        db.execute(
            "UPDATE projects SET limit_bytes=?,policy=? WHERE slug=?",
            params![limit_bytes, policy, project],
        )?;
        if !victims.is_empty() {
            erase(db, &project, &victims, &admin.actor())?;
            recalculate(db, &project)?;
        }
        event(db, &admin.actor(), "storage_policy", &project)?;
        Ok(json!({"ok":true}))
    })?;
    if result["ok"] == true {
        s.refresh_catalog()?;
    }
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    keep: bool,
}
pub async fn retain(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Path(id): Path<String>,
    Json(input): Json<Retention>,
) -> Reply {
    s.db(|db| {
        admin.check(db)?;
        if db.execute(
            "UPDATE releases SET keep=? WHERE id=? AND status='published'",
            params![input.keep, id],
        )? != 1
        {
            return Err(CONFLICT);
        }
        event(
            db,
            &admin.actor(),
            if input.keep { "retained" } else { "unretained" },
            &id,
        )?;
        Ok(Json(json!({"ok":true})))
    })
}

// Only consume work already reflected in the active public snapshot.
pub fn reclaim(site: &Site) -> Result<()> {
    let Some(snapshot) = site.catalog.load_full() else {
        return Ok(());
    };
    if snapshot.purge().is_empty() {
        return Ok(());
    }
    let _guard = Store::maintenance_lock(&site.store.root)?;
    let mut changed = false;
    for (id, cleanup_event) in snapshot.purge() {
        if site.batches.active(id)? {
            continue;
        }
        if let Err(err) = crate::ops::remove_batch_files(&site.store.root, id) {
            eprintln!("cannot reclaim release {id}: {}. Will retry.", err.1);
            continue;
        }
        if let Err(err) = site.db(|db| {
            if let Some(event_id) = cleanup_event {
                db.execute(
                    "DELETE FROM events WHERE id=? AND action='project_purge' AND subject=?",
                    params![event_id, id],
                )?;
                return Ok(());
            }
            db.execute("UPDATE files SET ready=0 WHERE release=?", [id])?;
            db.execute(
                "UPDATE releases SET purge=0 WHERE id=? AND status='removed'",
                [id],
            )?;
            Ok(())
        }) {
            eprintln!(
                "cannot record reclamation of release {id}: {}. Will retry.",
                err.1
            );
            continue;
        }
        changed = true;
    }
    if changed {
        site.refresh_catalog()?;
    }
    Ok(())
}
