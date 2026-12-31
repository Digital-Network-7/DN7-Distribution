use crate::store::*;
use axum::{
    Extension, Json,
    extract::{FromRequestParts, Request, State},
    http::{HeaderMap, header, request::Parts},
    middleware::Next,
    response::Response,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;

pub const UNAVAILABLE: Error = Error(
    axum::http::StatusCode::SERVICE_UNAVAILABLE,
    "DN7 ID unavailable",
);

pub async fn page(State(s): State<Site>, uri: axum::http::Uri, h: HeaderMap) -> Response {
    crate::oidc::page(&s, &h, &uri)
        .await
        .unwrap_or_else(crate::oidc::failure)
}

#[derive(Clone)]
pub struct Admin {
    pub id: String,
    pub subject: crate::oidc::Subject,
    pub access: crate::oidc::Access,
}
impl Admin {
    pub fn check(&self, db: &Connection) -> Result<()> {
        self.subject.check(db, &self.id)?;
        self.access.check(db)
    }
    pub fn actor(&self) -> String {
        self.subject.actor()
    }
}

pub async fn protect(State(s): State<Site>, mut req: Request, next: Next) -> Result<Response> {
    let path = req.uri().path();
    let headers = req.headers();
    let id = crate::oidc::session(headers)?;
    if headers.get("x-dn7-admin").is_none_or(|h| h != "1") {
        return Err(DENIED);
    }
    if let Some(origin) = headers.get(header::ORIGIN)
        && Some(origin.to_str().map_err(|_| DENIED)?) != s.server.public_origin.as_deref()
    {
        return Err(DENIED);
    }
    let activity = !matches!(path, "/changes" | "/me")
        && headers.get("x-dn7-activity").is_some_and(|v| v == "1");
    let admin = crate::oidc::provider(&s)?
        .authorize(&s, &id, activity)
        .await?;
    req.extensions_mut().insert(admin);
    Ok(next.run(req).await)
}

pub async fn me(State(s): State<Site>, Extension(admin): Extension<Admin>) -> Reply {
    let debug = crate::oidc::provider(&s)?.debug();
    s.read(|db| {
        admin.check(db)?;
        let mut data = rows(
            db,
            "SELECT sub AS id,username,nickname,picture FROM dn7_users WHERE sub=?",
            [&admin.subject.sub],
        )?
        .pop()
        .ok_or(AUTH)?;
        data["is_system_admin"] = json!(admin.access.is_system_admin);
        data["debug"] = json!(debug);
        data["mode"] = json!("dn7_id");
        Ok(Json(data))
    })
}
#[derive(Clone, Copy)]
pub enum Mode {
    Admin,
    Api,
}
pub enum Actor {
    Admin(Admin),
    Api(String),
}
impl FromRequestParts<Site> for Actor {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &Site) -> Result<Self> {
        match parts.extensions.get::<Mode>().ok_or(DENIED)? {
            Mode::Admin => Ok(Self::Admin(
                parts.extensions.get::<Admin>().cloned().ok_or(AUTH)?,
            )),
            Mode::Api => {
                let key = parts
                    .headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("Bearer "))
                    .ok_or(AUTH)?;
                Ok(Self::Api(sha(key)))
            }
        }
    }
}
pub struct Grant {
    pub project: Option<String>,
    pub owner: String,
    pub actor: String,
    pub permissions: Vec<String>,
}
impl Grant {
    pub fn require(&self, perm: &str) -> Result<()> {
        if self.project.is_none() || self.permissions.iter().any(|v| v == perm) {
            Ok(())
        } else {
            Err(DENIED)
        }
    }
}
impl Actor {
    // Recheck after long I/O and before the final write transaction.
    pub async fn recheck(&self, s: &Site) -> Result<()> {
        if let Self::Admin(admin) = self {
            crate::oidc::provider(s)?
                .authorize(s, &admin.id, false)
                .await?;
        }
        Ok(())
    }
    // Key-authenticated requests also update the last-used timestamp.
    pub fn query<T>(&self, site: &Site, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        match self {
            Self::Admin(_) => site.read(f),
            Self::Api(_) => site.db(f),
        }
    }

    pub fn grant(&self, db: &Connection) -> Result<Grant> {
        match self {
            Actor::Admin(admin) => {
                admin.check(db)?;
                Ok(Grant {
                    actor: admin.actor(),
                    project: None,
                    owner: "admin".into(),
                    permissions: vec![],
                })
            }
            Actor::Api(digest) => {
                let (id, project, permissions): (String, String, String) = db
                    .query_row(
                        "SELECT k.id,k.project,k.permissions
            FROM keys k JOIN projects p ON p.slug=k.project
            WHERE k.digest=? AND k.status='active'
            AND (k.expires IS NULL OR k.expires>?) AND p.enabled=1",
                        params![digest, now()],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?
                    .ok_or(AUTH)?;
                db.execute(
                    "UPDATE keys SET used=? WHERE id=? AND (used IS NULL OR used<?)",
                    params![now(), id, now()],
                )?;
                Ok(Grant {
                    project: Some(project),
                    actor: id.clone(),
                    owner: id,
                    permissions: permissions.split(',').map(String::from).collect(),
                })
            }
        }
    }
}
