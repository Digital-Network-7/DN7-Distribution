use crate::store::*;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Extension, Json,
    extract::{FromRequestParts, Request, State},
    http::{HeaderMap, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

pub fn hash(password: &str) -> Result<String> {
    if !(12..=256).contains(&password.len()) {
        return Err(Error(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "password must be 12–256 bytes",
        ));
    }
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| INTERNAL)?;
    let salt = SaltString::encode_b64(&bytes).map_err(|_| INTERNAL)?;
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| INTERNAL)?
        .to_string())
}
fn verify(password: &str, encoded: &str) -> Result<()> {
    let parsed = PasswordHash::new(encoded).map_err(|_| INTERNAL)?;
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .map_err(|_| AUTH)
}
pub fn session(headers: &HeaderMap) -> Result<String> {
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .ok_or(AUTH)?;
    let id = cookie
        .split(';')
        .find_map(|c| c.trim().strip_prefix("dn7_session="))
        .ok_or(AUTH)?;
    Ok(sha(id))
}
pub fn check(db: &Connection, digest: &str) -> Result<()> {
    let valid: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE digest=? AND expires>?)",
        params![digest, now()],
        |r| r.get(0),
    )?;
    if valid { Ok(()) } else { Err(AUTH) }
}
pub async fn protect(State(s): State<Site>, req: Request, next: Next) -> Result<Response> {
    let headers = req.headers();
    if headers.get("x-dn7-admin").is_none_or(|h| h != "1") {
        return Err(DENIED);
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let origin = origin.to_str().map_err(|_| DENIED)?;
        if let Some(expected) = &s.server.public_origin {
            if origin != expected {
                return Err(DENIED);
            }
        } else {
            let host = headers
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .or_else(|| req.uri().authority().map(|a| a.as_str()))
                .ok_or(DENIED)?;
            if origin
                != format!(
                    "{}://{host}",
                    if s.server.tls_cert.is_some() {
                        "https"
                    } else {
                        "http"
                    }
                )
            {
                return Err(DENIED);
            }
        }
    }
    if req.uri().path() != "/login" {
        let sid = session(headers)?;
        s.read(|db| check(db, &sid))?;
    }
    Ok(next.run(req).await)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    username: String,
    password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    current: String,
    username: Option<String>,
    password: Option<String>,
}

pub fn validate_username(name: &str) -> Result<()> {
    if name.is_empty()
        || name.chars().count() > 64
        || name.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(Error(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "username must be 1–64 characters without whitespace or control characters",
        ));
    }
    Ok(())
}

fn account(db: &Connection) -> Result<(String, String)> {
    db.query_row("SELECT username,password FROM admin WHERE id=1", [], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
    .optional()?
    .ok_or(AUTH)
}

pub async fn me(State(s): State<Site>) -> Reply {
    let name = s.read(|db| {
        Ok(
            db.query_row("SELECT username FROM admin WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })?,
        )
    })?;
    Ok(Json(json!({"admin":true,"username":name})))
}

#[derive(Default)]
pub struct LoginLimits {
    attempts: std::collections::HashMap<std::net::IpAddr, Vec<i64>>,
    next_prune: i64,
}
impl LoginLimits {
    fn check(&mut self, ip: std::net::IpAddr, at: i64) -> Result<()> {
        if at >= self.next_prune {
            self.attempts
                .retain(|_, times| times.last().is_some_and(|t| *t > at - 60));
            self.next_prune = at + 60;
        }
        const MAX_SOURCES: usize = 4096;
        let ip = crate::proxy::limit_key(ip);
        if self.attempts.len() >= MAX_SOURCES
            && !self.attempts.contains_key(&ip)
            && let Some((&oldest, _)) = self
                .attempts
                .iter()
                .min_by_key(|(_, times)| times.last().copied())
        {
            self.attempts.remove(&oldest);
        }
        let times = self.attempts.entry(ip).or_default();
        times.retain(|t| *t > at - 60);
        if times.len() >= 10 {
            return Err(BUSY);
        }
        times.push(at);
        Ok(())
    }
}

#[test]
fn login_limit_is_per_ip_and_expires() {
    let mut limits = LoginLimits::default();
    for n in 0..=220 {
        limits.check([192, 0, 2, n].into(), 100).unwrap();
    }
    let ip = [192, 0, 2, 1].into();
    for _ in 1..10 {
        limits.check(ip, 101).unwrap();
    }
    assert_eq!(limits.check(ip, 159).unwrap_err().0, BUSY.0);
    limits.check([192, 0, 2, 250].into(), 159).unwrap();
    limits.check(ip, 160).unwrap();
    assert_eq!(limits.attempts.len(), 2);
}

pub async fn login(
    State(s): State<Site>,
    Extension(address): Extension<crate::proxy::IpStatus>,
    Json(input): Json<Login>,
) -> Result<Response> {
    let ip = address.client_ip;
    let pwd = Zeroizing::new(input.password);
    s.logins.lock().map_err(|_| INTERNAL)?.check(ip, now())?;
    let _permit = s.passwords.try_acquire().map_err(|_| BUSY)?;
    let stored = s.read(account)?;
    tokio::task::block_in_place(|| verify(&pwd, &stored.1))?;
    if input.username != stored.0 {
        return Err(AUTH);
    }
    let id = token()?;
    s.db(|db| {
        if stored != account(db)? {
            return Err(AUTH);
        }
        db.execute("DELETE FROM sessions WHERE expires<=?", [now()])?;
        db.execute(
            "INSERT INTO sessions VALUES (?,?)",
            params![sha(&id), now() + 43200],
        )?;
        event(db, "admin", "login", "")
    })?;
    let secure = if s.server.tls_cert.is_some() || s.server.trusted_proxy.is_some() {
        "; Secure"
    } else {
        ""
    };
    Ok((
        [(
            header::SET_COOKIE,
            format!(
                "dn7_session={id}; HttpOnly; SameSite=Strict; Path=/admin/; Max-Age=43200{secure}"
            ),
        )],
        Json(json!({"ok":true,"username":stored.0})),
    )
        .into_response())
}
pub async fn logout(State(s): State<Site>, h: HeaderMap) -> Result<Response> {
    s.db(|db| {
        db.execute("DELETE FROM sessions WHERE digest=?", [session(&h)?])?;
        event(db, "admin", "logout", "")
    })?;
    Ok(signed_out())
}

fn signed_out() -> Response {
    (
        [(
            header::SET_COOKIE,
            "dn7_session=; HttpOnly; SameSite=Strict; Path=/admin/; Max-Age=0",
        )],
        Json(json!({"ok":true})),
    )
        .into_response()
}

pub async fn change(
    State(s): State<Site>,
    h: HeaderMap,
    Json(input): Json<Change>,
) -> Result<Response> {
    let _permit = s.passwords.try_acquire().map_err(|_| BUSY)?;
    let stored = s.read(account)?;
    let name = input.username.as_deref().unwrap_or(&stored.0);
    validate_username(name)?;
    if input.password.is_none() && name == stored.0 {
        return Err(BAD);
    }
    let current = Zeroizing::new(input.current);
    let password = input.password.map(Zeroizing::new);
    let fresh = tokio::task::block_in_place(|| {
        verify(&current, &stored.1).map_err(|_| DENIED)?;
        password.as_ref().map(|p| hash(p)).transpose()
    })?;
    s.db(|db| {
        check(db, &session(&h)?)?;
        if account(db)? != stored {
            return Err(AUTH);
        }
        db.execute(
            "UPDATE admin SET username=?, password=coalesce(?,password) WHERE id=1",
            params![name, fresh],
        )?;
        db.execute("DELETE FROM sessions", [])?;
        event(db, "admin", "account_changed", "")
    })?;
    Ok(signed_out())
}

#[derive(Clone, Copy)]
pub enum Mode {
    Admin,
    Api,
}
pub enum Actor {
    Admin(String),
    Api(String),
}
impl FromRequestParts<Site> for Actor {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &Site) -> Result<Self> {
        match parts.extensions.get::<Mode>().ok_or(DENIED)? {
            Mode::Admin => Ok(Self::Admin(session(&parts.headers)?)),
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
    // Key-authenticated requests also update the last-used timestamp.
    pub fn query<T>(&self, site: &Site, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        match self {
            Self::Admin(_) => site.read(f),
            Self::Api(_) => site.db(f),
        }
    }

    pub fn grant(&self, db: &Connection) -> Result<Grant> {
        match self {
            Actor::Admin(sid) => {
                check(db, sid)?;
                Ok(Grant {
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
                    owner: id,
                    permissions: permissions.split(',').map(String::from).collect(),
                })
            }
        }
    }
}

#[test]
fn login_limits_bound_sources_and_share_ipv6_prefixes() {
    let mut limits = LoginLimits::default();
    for n in 1..=10 {
        limits
            .check(format!("2001:db8:1:2::{n}").parse().unwrap(), 100)
            .unwrap();
    }
    assert_eq!(
        limits
            .check("2001:db8:1:2::ffff".parse().unwrap(), 101)
            .unwrap_err()
            .0,
        BUSY.0
    );
    limits
        .check("2001:db8:1:3::1".parse().unwrap(), 101)
        .unwrap();
    for n in 1..=4096u32 {
        limits
            .check(std::net::Ipv4Addr::from(n).into(), 102)
            .unwrap();
    }
    assert_eq!(limits.attempts.len(), 4096);
    assert!(
        !limits
            .attempts
            .contains_key(&"2001:db8:1:2::".parse().unwrap())
    );
}
