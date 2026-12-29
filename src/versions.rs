//! Transactional release policies.
use crate::store::*;
use axum::{
    Json,
    extract::{Path, State},
};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::json;

pub fn infer(version: &str) -> &'static str {
    if version
        .to_ascii_lowercase()
        .split(['-', '.', '_', '+'])
        .any(|part| {
            [
                "alpha", "beta", "rc", "pre", "preview", "dev", "nightly", "canary", "snapshot",
            ]
            .iter()
            .any(|p| part.starts_with(p))
        })
    {
        "preview"
    } else {
        "stable"
    }
}
pub fn valid_channel(c: &str) -> Result<()> {
    if matches!(c, "preview" | "stable" | "none") {
        Ok(())
    } else {
        Err(BAD)
    }
}

pub async fn classify(
    State(s): State<Site>,
    actor: crate::auth::Actor,
    Path(selector): Path<String>,
    Json(input): Json<serde_json::Map<String, serde_json::Value>>,
) -> Reply {
    let (changed, response) = s.db(|db| {
        let grant = actor.grant(db)?;
        grant.require("classify")?;
        if input.len() != 1 {
            return Err(BAD);
        }
        let channel = input.get("channel").and_then(|v| v.as_str()).ok_or(BAD)?;
        valid_channel(channel)?;

        // The admin route takes a release ID. A project key only accepts a
        // version string, scoped to the project from its grant.
        let id: String = match &grant.project {
            Some(project) => db.query_row(
                "SELECT id FROM releases WHERE project=? AND version=?",
                params![project, selector],
                |row| row.get(0),
            )?,
            None => selector,
        };
        let (project, version, status, current): (String, String, String, String) = db.query_row(
            "SELECT project,version,status,channel FROM releases WHERE id=?",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        if status != "published" {
            return Err(CONFLICT);
        }
        let changed = current != channel;
        if changed {
            db.execute(
                "UPDATE releases SET channel=? WHERE id=?",
                params![channel, id],
            )?;
            refresh_release(db, &s.server, &id, true)?;
            event(
                db,
                &grant.owner,
                "channel_changed",
                &format!("{project}/{version}/{channel}"),
            )?;
        }
        let target = |name: &str| {
            db.query_row(
                "SELECT CASE WHEN document IS NOT NULL AND signature IS NOT NULL THEN target END
                 FROM pointers WHERE project=? AND name=?",
                params![project, name],
                |row| row.get::<_, Option<String>>(0),
            )
        };
        let response = json!({
            "ok": true, "version": version, "channel": channel, "changed": changed,
            "latest": target("latest")?, "preview": target("preview")?,
        });
        Ok((changed, response))
    })?;
    if changed {
        s.refresh_catalog()?;
    }
    Ok(Json(response))
}

pub fn semver(v: &str) -> Option<semver::Version> {
    semver::Version::parse(v.strip_prefix('v').unwrap_or(v)).ok()
}
pub(crate) struct Candidate {
    pub(crate) version: String,
    rank: semver::Version,
    pub(crate) stable: bool,
}
pub(crate) fn candidates(db: &Connection, project: &str) -> Result<Vec<Candidate>> {
    let mut st = db.prepare(
        "SELECT version,channel FROM releases WHERE project=? AND status='published'
        AND channel!='none' ORDER BY updated,version",
    )?;
    let mut rows = st.query([project])?;
    let mut list = Vec::new();
    while let Some(row) = rows.next()? {
        let version: String = row.get(0)?;
        if let Some(rank) = semver(&version) {
            list.push(Candidate {
                version,
                rank,
                stable: row.get::<_, String>(1)? == "stable",
            });
        }
    }
    list.sort_by(|a, b| b.rank.cmp_precedence(&a.rank));
    Ok(list)
}
fn eligible(name: &str, v: &Candidate) -> bool {
    name == "preview" || (name == "latest" && v.stable)
}

pub fn recalculate(db: &Connection, project: &str) -> Result<()> {
    let options = candidates(db, project)?;
    let mut latest: Option<&Candidate> = None;
    for name in ["latest", "preview"] {
        let lock: Option<String> = db.query_row(
            "SELECT (SELECT locked FROM pointers WHERE project=? AND name=?)",
            [project, name],
            |r| r.get(0),
        )?;
        let valid = |v: &&Candidate| eligible(name, v);
        let pinned = options
            .iter()
            .filter(valid)
            .find(|v| Some(&v.version) == lock.as_ref());
        let mut effective = pinned.or_else(|| options.iter().find(valid));
        if name == "latest" {
            latest = effective;
        } else if let (Some(floor), Some(target)) = (latest, effective)
            && floor.rank.cmp_precedence(&target.rank).is_gt()
        {
            effective = latest;
        }
        db.execute(
            "INSERT INTO pointers(project,name,locked,target) VALUES(?,?,?,?)
            ON CONFLICT(project,name) DO UPDATE SET locked=excluded.locked,target=excluded.target,
               document=CASE WHEN target IS excluded.target THEN document END,
               signature=CASE WHEN target IS excluded.target THEN signature END,
               expires=CASE WHEN target IS excluded.target AND locked IS excluded.locked THEN expires ELSE 0 END",
            params![
                project,
                name,
                pinned.map(|c| &c.version),
                effective.map(|c| &c.version)
            ],
        )?;
    }
    Ok(())
}

pub fn refresh_release(
    db: &Connection,
    server: &crate::config::Server,
    id: &str,
    published: bool,
) -> Result<()> {
    let project: String = db.query_row("SELECT project FROM releases WHERE id=?", [id], |r| {
        r.get(0)
    })?;
    if !published {
        return after_removal(db, server, &project);
    }
    recalculate(db, &project)?;
    crate::signing::sign(db, server, &project, Some(id))
}

// Never expose a new target with an old signature. Keep the sequence for renewal.
pub fn after_removal(db: &Connection, server: &crate::config::Server, project: &str) -> Result<()> {
    recalculate(db, project)?;
    // A compatible fallback can be removed without moving the project-wide pointer.
    // Hide it before the signing savepoint so even a failed renewal cannot serve it.
    let affected=db.execute("DELETE FROM resolutions WHERE project=?1 AND NOT EXISTS(
        SELECT 1 FROM releases r WHERE r.project=?1 AND r.version=resolutions.version AND r.status='published')",[project])?;
    if affected > 0 {
        db.execute("UPDATE pointers SET expires=0 WHERE project=?", [project])?;
    }
    if affected == 0
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pointers WHERE project=? AND (document IS NULL OR expires=0))",
            [project],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(());
    }
    // A failure partway through signing must not undo the removal or leave
    // partially updated pointers. expires=0 lets the renewal task retry.
    db.execute_batch("SAVEPOINT sign_after_removal")?;
    if let Err(error) = crate::signing::sign(db, server, project, None) {
        db.execute_batch("ROLLBACK TO sign_after_removal")?;
        eprintln!("pointer signing deferred for {project}: {}", error.1);
    }
    db.execute_batch("RELEASE sign_after_removal")?;
    Ok(())
}

pub async fn pointers(State(s): State<Site>, Path(project): Path<String>) -> Reply {
    s.read(|db| {
        let mut data = json!({});
        for row in rows(
            db,
            "SELECT name,locked,target FROM pointers WHERE project=?",
            [&project],
        )? {
            data[row["name"].as_str().ok_or(INTERNAL)?] = row.clone();
        }
        let options = candidates(db, &project)?;
        for name in ["latest", "preview"] {
            data[name]["choices"] = json!(
                options
                    .iter()
                    .filter(|v| eligible(name, v))
                    .map(|v| &v.version)
                    .collect::<Vec<_>>()
            );
        }
        Ok(Json(data))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    version: serde_json::Value,
}

pub async fn pin(
    State(s): State<Site>,
    Path((project, name)): Path<(String, String)>,
    Json(input): Json<Lock>,
) -> Reply {
    if !matches!(name.as_str(), "latest" | "preview") {
        return Err(BAD);
    }
    let version = match &input.version {
        serde_json::Value::String(v) => Some(v),
        serde_json::Value::Null => None,
        _ => return Err(BAD),
    };
    s.catalog_change(|db| {
        if let Some(v) = version
            && !candidates(db, &project)?
                .iter()
                .any(|c| eligible(&name, c) && c.version == *v)
        {
            return Err(BAD);
        }
        db.execute(
            "INSERT INTO pointers(project,name,locked) VALUES(?,?,?)
            ON CONFLICT(project,name) DO UPDATE SET locked=excluded.locked",
            params![project, name, version],
        )?;
        recalculate(db, &project)?;
        crate::signing::sign(db, &s.server, &project, None)?;
        event(
            db,
            "admin",
            "pointer_changed",
            &format!("{project}/{name}/{}", input.version),
        )?;
        Ok(Json(json!({"ok":true})))
    })
}
