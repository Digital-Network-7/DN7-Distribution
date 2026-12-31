use crate::{auth, store::*};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post, put},
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

pub fn routes(production: bool) -> Router<Site> {
    let mut routes = Router::new().route("/logout", post(crate::oidc::logout::start));
    if production {
        routes = routes
            .route("/changes", get(crate::oidc::events::changes))
            .route("/account-link", post(crate::oidc::logout::account))
            .route(
                "/settings/access",
                get(crate::oidc::access::list).put(crate::oidc::access::save),
            );
    }
    routes
        .route("/me", get(auth::me))
        .route("/projects", get(projects).post(create_project))
        .route("/projects/{project}/storage", put(crate::quota::storage))
        .route("/releases/{id}/keep", put(crate::quota::retain))
        .route(
            "/projects/{project}/pointers",
            get(crate::versions::pointers),
        )
        .route(
            "/projects/{project}/pointers/{name}",
            put(crate::versions::pin),
        )
        .route(
            "/projects/{project}",
            put(edit_project).delete(delete_project),
        )
        .route(
            "/releases/{id}/files/{file}/platform",
            put(crate::releases::set_platform),
        )
        .route("/releases/{id}/channel", put(crate::versions::classify))
        .route("/keys", get(keys).post(create_key))
        .route("/keys/{id}", post(key_action))
        .route("/overview", get(overview))
        .route(
            "/settings",
            get(read_settings)
                .put(update_settings)
                .patch(patch_settings),
        )
        .route("/settings/proxy/status", get(crate::proxy::status))
        .route(
            "/settings/proxy",
            get(crate::proxy::read).put(crate::proxy::update),
        )
}
fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    slug: String,
    name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    name: String,
    enabled: bool,
}
async fn projects(State(s): State<Site>) -> Reply {
    s.traffic.flush(&s)?;
    Ok(Json(s.read(|db| {
        Ok(rows(
            db,
            "SELECT p.*,coalesce(c.created_id,0) created_id,(SELECT coalesce(sum(f.bytes),0) FROM files f JOIN releases u ON u.id=f.release
                    WHERE u.project=p.slug AND u.status!='removed') used_bytes,coalesce(r.versions,0) versions, max(p.updated,coalesce(r.changed,0)) last_update,
                    coalesce((SELECT sum(downloads) FROM project_days WHERE project=p.slug),0) downloads
             FROM projects p LEFT JOIN (
                 SELECT project,sum(status='published') versions,max(updated) changed
                 FROM releases WHERE status!='pending' GROUP BY project
             ) r ON r.project=p.slug
             LEFT JOIN (
                 SELECT subject,max(id) created_id FROM events
                 WHERE action='project_created' GROUP BY subject
             ) c ON c.subject=p.slug ORDER BY p.slug",
            [],
        )?
        .into())
    })?))
}
async fn create_project(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Json(v): Json<Create>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    let slug = &v.slug;
    if !text(&v.name, 128)
        || slug.is_empty()
        || slug.len() > 64
        || slug.starts_with('-')
        || slug.ends_with('-')
        || !slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || matches!(slug.as_str(), "api" | "admin" | "healthz" | "assets")
    {
        return Err(BAD);
    }
    s.catalog_change(|db| {
        admin.check(db)?;
        db.execute(
            "INSERT INTO projects(slug,name,updated) VALUES(?,?,?)",
            params![slug, v.name.trim(), now()],
        )?;
        event(db, &admin.actor(), "project_created", slug)
    })?;
    Ok((StatusCode::CREATED, Json(json!({"slug":slug}))))
}
async fn edit_project(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Path(project): Path<String>,
    Json(v): Json<Edit>,
) -> Reply {
    if !text(&v.name, 128) {
        return Err(BAD);
    }
    s.catalog_change(|db| {
        admin.check(db)?;
        if db.execute(
            "UPDATE projects SET name=?,enabled=?,updated=? WHERE slug=?",
            params![v.name.trim(), v.enabled, now(), project],
        )? == 0
        {
            return Err(MISSING);
        }
        event(
            db,
            &admin.actor(),
            if v.enabled {
                "project_updated"
            } else {
                "project_disabled"
            },
            &project,
        )
    })?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmDelete {
    confirm: String,
    created_id: i64,
}

// Only the session-protected admin router exposes project deletion. A release
// key with the delete permission can never use it.
async fn delete_project(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Path(project): Path<String>,
    input: Option<Json<ConfirmDelete>>,
) -> Reply {
    let Json(input) = input.ok_or(BAD)?;
    if input.confirm != project {
        return Err(BAD);
    }
    s.catalog_change(|db| {
        admin.check(db)?;
        // A delayed confirmation must not delete a replacement with the same path.
        let created_id: i64 = db.query_row(
            "SELECT coalesce((SELECT max(id) FROM events
             WHERE action='project_created' AND subject=?1),0) FROM projects WHERE slug=?1",
            [&project],
            |r| r.get(0),
        )?;
        if input.created_id != created_id {
            return Err(CONFLICT);
        }
        // Keep only opaque batch IDs as durable cleanup work. The reclaimer
        // consumes them after the new public snapshot is visible.
        db.execute(
            "INSERT INTO events(at,actor,action,subject)
             SELECT ?1,'system','project_purge',id FROM releases WHERE project=?2",
            params![now(), project],
        )?;
        db.execute("DELETE FROM pointers WHERE project=?", [&project])?;
        db.execute("DELETE FROM keys WHERE project=?", [&project])?;
        db.execute("DELETE FROM project_days WHERE project=?", [&project])?;
        // File rows cascade from releases.
        db.execute("DELETE FROM releases WHERE project=?", [&project])?;
        if db.execute("DELETE FROM projects WHERE slug=?", [&project])? != 1 {
            return Err(MISSING);
        }
        event(db, &admin.actor(), "project_deleted", &project)
    })?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    project: String,
    name: String,
    expires: Option<i64>,
    permissions: Option<Vec<String>>,
}
async fn keys(State(s): State<Site>) -> Reply {
    Ok(Json(s.read(|db| {
        Ok(rows(
            db,
            "SELECT id,project,name,prefix,permissions,status,expires,used,created
            FROM keys ORDER BY created DESC",
            [],
        )?
        .into())
    })?))
}
async fn create_key(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Json(v): Json<Key>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    let mut perms = v
        .permissions
        .unwrap_or_else(|| vec!["upload".into(), "publish".into()]);
    if !text(&v.name, 100)
        || v.expires.is_some_and(|t| t <= now())
        || perms.is_empty()
        || perms.iter().any(|p| {
            !matches!(
                p.as_str(),
                "upload" | "publish" | "read" | "delete" | "classify"
            )
        })
    {
        return Err(BAD);
    }
    perms.sort();
    perms.dedup();
    let key = format!("dn7_{}", token()?);
    let id = token()?;
    s.db(|db| {
        admin.check(db)?;
        if db.execute(
            "INSERT INTO keys(id,project,name,digest,prefix,permissions,expires,created)
            SELECT ?,slug,?,?,?,?,?,?
            FROM projects WHERE slug=? AND enabled=1",
            params![
                id,
                v.name,
                sha(&key),
                &key[..12],
                perms.join(","),
                v.expires,
                now(),
                v.project
            ],
        )? == 0
        {
            return Err(MISSING);
        }
        event(db, &admin.actor(), "key_created", &id)
    })?;
    Ok((StatusCode::CREATED, Json(json!({"id":id,"key":key}))))
}
#[derive(Deserialize)]
struct Action {
    action: String,
}
async fn key_action(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Path(id): Path<String>,
    Json(v): Json<Action>,
) -> Reply {
    let status = match v.action.as_str() {
        "revoke" => "revoked",
        "disable" => "disabled",
        "enable" => "active",
        _ => return Err(BAD),
    };
    s.db(|db| {
        admin.check(db)?;
        if db.execute(
            "UPDATE keys SET status=? WHERE id=? AND status<>'revoked'",
            params![status, id],
        )? == 0
        {
            return Err(CONFLICT);
        }
        event(db, &admin.actor(), &format!("key_{status}"), &id)
    })?;
    Ok(Json(json!({"ok":true})))
}
async fn read_settings(State(s): State<Site>) -> Result<Json<Settings>> {
    Ok(Json(s.read(settings)?))
}
#[derive(Deserialize)]
#[serde(tag = "card", rename_all = "snake_case", deny_unknown_fields)]
enum Card {
    Site {
        title: String,
        footer: String,
        github: String,
        logo: String,
    },
    ApiLimits {
        api_rps: u32,
        api_ip_rps: u32,
        api_ip_burst: u32,
    },
    Limits {
        max_connections: u32,
        per_ip: u32,
        mbps: u32,
        ip_mbps: u32,
        connection_mbps: u32,
    },
}

async fn patch_settings(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Json(card): Json<Card>,
) -> Reply {
    s.settings_change(|db| {
        let current = settings(db)?;
        let next = match card {
            Card::Site {
                title,
                footer,
                github,
                logo,
            } => Settings {
                title,
                footer,
                github,
                logo,
                ..current
            },
            Card::ApiLimits {
                api_rps,
                api_ip_rps,
                api_ip_burst,
            } => Settings {
                api_rps,
                api_ip_rps,
                api_ip_burst,
                ..current
            },
            Card::Limits {
                max_connections,
                per_ip,
                mbps,
                ip_mbps,
                connection_mbps,
            } => Settings {
                max_connections,
                per_ip,
                mbps,
                ip_mbps,
                connection_mbps,
                ..current
            },
        };
        save_settings(db, &admin, next)
    })
}
async fn update_settings(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Json(v): Json<Settings>,
) -> Reply {
    s.settings_change(|db| save_settings(db, &admin, v))
}
fn save_settings(db: &rusqlite::Connection, admin: &auth::Admin, v: Settings) -> Reply {
    admin.check(db)?;
    let link = |s: &str| {
        s.len() <= 512 && s.starts_with("https://") && s.parse::<axum::http::Uri>().is_ok()
    };
    if !text(&v.title, 80)
        || v.footer.len() > 160
        || !link(&v.github)
        || (!v.logo.is_empty() && !link(&v.logo))
        || v.max_connections > 10000
        || !(1..=10000).contains(&v.per_ip)
        || !(1..=1_000_000).contains(&v.api_ip_burst)
        || [
            v.mbps,
            v.ip_mbps,
            v.connection_mbps,
            v.api_rps,
            v.api_ip_rps,
        ]
        .iter()
        .any(|&n| n > 1000000)
    {
        return Err(BAD);
    }
    db.execute(
        "UPDATE site SET settings=?",
        [serde_json::to_string(&v).map_err(|_| INTERNAL)?],
    )?;
    event(db, &admin.actor(), "settings_updated", "")?;
    Ok(Json(json!({"ok":true})))
}
async fn overview(State(s): State<Site>) -> Reply {
    s.traffic.flush(&s)?;
    s.read(|db| {
        let mut info = rows(
            db,
            "SELECT (SELECT count(*) FROM projects) projects,
                    (SELECT count(*) FROM releases WHERE status='published') versions,
                    count(*) files, coalesce(sum(f.bytes),0) bytes,
                    (SELECT coalesce(sum(bytes),0) FROM files WHERE ready=1) stored_bytes,
                    (SELECT traffic FROM site) traffic,
                    (SELECT downloads FROM download_stats) downloads,
                    (SELECT unique_ips FROM download_stats) unique_ips,
                    (SELECT started FROM download_stats) counting_since
             FROM files f JOIN releases r ON f.release=r.id WHERE r.status='published'",
            [],
        )?
        .pop()
        .ok_or(INTERNAL)?;
        let today = crate::download::reporting_day(now());
        let first =
            crate::download::reporting_day(info["counting_since"].as_i64().ok_or(INTERNAL)?);
        info["days"] = rows(
            db,
            "WITH RECURSIVE dates(day) AS (
                SELECT ?1-29 UNION ALL SELECT day+1 FROM dates WHERE day<?1
             )
             SELECT dates.day AS day,
                    CASE WHEN dates.day>=?2 THEN coalesce(d.downloads,0) END downloads,
                    CASE WHEN dates.day>=?2 THEN coalesce(d.unique_ips,0) END unique_ips,
                    CASE WHEN dates.day>=?2 THEN coalesce(d.traffic,0) END traffic,
                    coalesce((SELECT sum(downloads) FROM project_days WHERE day=dates.day),0) project_downloads
               FROM dates LEFT JOIN download_days d ON d.day=dates.day ORDER BY dates.day",
            params![today, first],
        )?
        .into();
        // Only send daily series for candidates that can appear in a top five.
        info["project_days"] = rows(
            db,
            "WITH periods(n) AS (VALUES(7),(14),(30)),
             totals AS (
                 SELECT n,project,sum(downloads) downloads,sum(traffic) traffic
                 FROM periods JOIN project_days ON day BETWEEN ?1-n+1 AND ?1
                 GROUP BY n,project
             ), ranked AS (
                 SELECT project,
                    row_number() OVER (PARTITION BY n ORDER BY downloads DESC,project) by_count,
                    row_number() OVER (PARTITION BY n ORDER BY traffic DESC,project) by_bytes
                 FROM totals
             )
             SELECT d.*,p.name FROM project_days d JOIN projects p ON p.slug=d.project
             WHERE d.day BETWEEN ?1-29 AND ?1 AND d.project IN
                 (SELECT project FROM ranked WHERE by_count<=5 OR by_bytes<=5)
             ORDER BY d.project,d.day",
            [today],
        )?.into();
        info["events"] = rows(
            db,
            "SELECT at,actor,action,subject FROM events WHERE action!='project_purge' ORDER BY id DESC LIMIT 40",
            [],
        )?
        .into();
        Ok(Json(info))
    })
}
