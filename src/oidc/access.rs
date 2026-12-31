//! Group memberships and system administrator status apply only to the
//! current request. Profiles, login cookies and sessions never store grants.
use super::{Provider, UNAVAILABLE, provider, provider::json_body};
use crate::{auth::Admin, store::*};
use axum::{Extension, Json, extract::State};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone)]
pub struct Access {
    pub is_system_admin: bool,
    pub(super) groups: Vec<Uuid>,
    pub(super) exp: i64,
}

impl Access {
    pub fn check(&self, db: &Connection) -> Result<()> {
        if self.exp <= now() {
            return Err(AUTH);
        }
        if self.is_system_admin {
            return Ok(());
        }
        let mut query = db.prepare_cached("SELECT 1 FROM admin_access_groups WHERE group_id=?")?;
        for group in &self.groups {
            if query.exists([group.to_string()])? {
                return Ok(());
            }
        }
        Err(DENIED)
    }
}

#[derive(Deserialize, Serialize)]
struct Group {
    id: Uuid,
    name: String,
}
#[derive(Deserialize)]
struct Directory {
    items: Vec<Group>,
}

async fn directory(s: &Site, admin: &Admin) -> Result<Directory> {
    let p = provider(s)?;
    require_policy_admin(p, admin)?;
    let result: Directory =
        json_body(p.remote.basic(reqwest::Method::GET, "/api/v1/app/groups")).await?;
    let mut ids = BTreeSet::new();
    if result
        .items
        .iter()
        .any(|g| g.id.is_nil() || g.name.trim().is_empty() || !ids.insert(g.id))
    {
        return Err(UNAVAILABLE);
    }
    Ok(result)
}
fn require_policy_admin(p: &Provider, admin: &Admin) -> Result<()> {
    if p.debug() || !admin.access.is_system_admin {
        return Err(DENIED);
    }
    Ok(())
}
fn selected(db: &Connection) -> Result<BTreeSet<String>> {
    let mut stmt = db.prepare("SELECT group_id FROM admin_access_groups ORDER BY group_id")?;
    Ok(stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub async fn list(State(s): State<Site>, Extension(admin): Extension<Admin>) -> Reply {
    let directory = directory(&s, &admin).await?;
    let groups = s.read(|db| {
        admin.check(db)?;
        selected(db)
    })?;
    Ok(Json(json!({"items":directory.items,"groups":groups})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    groups: Vec<Uuid>,
}

pub async fn save(
    State(s): State<Site>,
    Extension(admin): Extension<Admin>,
    Json(input): Json<Selection>,
) -> Reply {
    let p = provider(&s)?;
    require_policy_admin(p, &admin)?;
    let groups: BTreeSet<String> = input.groups.iter().map(Uuid::to_string).collect();
    if groups.len() != input.groups.len() {
        return Err(BAD);
    }
    if !groups.is_empty() {
        let available = directory(&s, &admin).await?;
        let valid = available
            .items
            .into_iter()
            .map(|v| v.id.to_string())
            .collect();
        if !groups.is_subset(&valid) {
            return Err(BAD);
        }
        // The caller can lose the system role while the directory request is in flight.
        require_policy_admin(p, &p.authorize(&s, &admin.id, false).await?)?;
    }
    let changed = s.db(|db| {
        admin.check(db)?;
        let old = selected(db)?;
        if old == groups {
            return Ok(false);
        }
        db.execute("DELETE FROM admin_access_groups", [])?;
        for id in &groups {
            db.execute("INSERT INTO admin_access_groups(group_id) VALUES(?)", [id])?;
        }
        event(
            db,
            &admin.actor(),
            "access_changed",
            &json!({"from":old,"to":groups}).to_string(),
        )?;
        Ok(true)
    })?;
    if changed {
        p.signal("", None);
    }
    Ok(Json(json!({"groups":groups})))
}
