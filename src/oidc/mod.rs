//! Internal DN7 ID authentication. Public and project API routes never call this module.
pub(crate) mod access;
mod browser;
pub use access::Access;
pub(crate) mod events;
pub(crate) mod logout;
mod provider;
mod sessions;
#[cfg(test)]
mod tests;
mod vault;

use crate::{auth::UNAVAILABLE, config, store::*};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use openidconnect::PkceCodeChallenge;
use provider::Remote;
use ring::hmac;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
use vault::Vault;

const SESSION: &str = "__Secure-dn7_dist";
const LOGIN: &str = "__Secure-dn7_login";
const MAX_SESSION: i64 = 30 * 86400;
const MALFORMED: Error = Error(StatusCode::BAD_REQUEST, "invalid protocol request");

#[derive(Clone, Serialize, Deserialize)]
pub struct Subject {
    pub sub: String,
    pub sid: Uuid,
}
impl Subject {
    fn binding(&self) -> String {
        sha(format!("{}:{}", self.sub, self.sid))
    }
    pub fn actor(&self) -> String {
        format!("dn7_id:{}", self.sub)
    }
}

pub struct Provider {
    remote: Remote,
    vault: Vault,
    rotations: crate::store::KeyedLocks,
    changes: tokio::sync::broadcast::Sender<events::Change>,
    work: tokio::sync::Notify,
    event_key: Option<hmac::Key>,
}

impl Provider {
    pub fn debug(&self) -> bool {
        self.remote.debug
    }
    pub fn load(
        store: &Store,
        config: &config::IdConfig,
        origin: &str,
        issuer: &str,
    ) -> Result<Self> {
        let config::Credentials {
            client,
            secret,
            events,
        } = config.credentials()?;
        let remote = Remote::new(
            issuer,
            origin,
            client,
            secret,
            config.environment == config::Environment::Debug,
        )?;
        let client_digest = sha(remote.client.as_bytes());
        let mut db = store.conn.lock().map_err(|_| INTERNAL)?;
        let tx = db.transaction()?;
        // The environment is fixed when a data directory is first configured.
        // A typo in a new client ID cannot permanently bind the client before consent.
        if tx.execute(
            "UPDATE auth_policy SET environment=?1 WHERE id=1
            AND (environment IS NULL OR environment=?1)
            AND ((issuer IS NULL AND client_digest IS NULL) OR (issuer=?2 AND client_digest=?3))",
            params![config.environment.name(), issuer, client_digest],
        )? != 1
        {
            return Err(UNAVAILABLE);
        }
        let occupied: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM dn7_sessions UNION ALL SELECT 1 FROM dn7_flows)",
            [],
            |r| r.get(0),
        )?;
        let vault = Vault::load(&store.root, occupied)?;
        // A process may have stopped after the issuer consumed a refresh token.
        // Never retry a possibly spent member of the rotating chain.
        tx.execute(
            "DELETE FROM dn7_sessions WHERE refreshing=1 OR expires<=?",
            [now()],
        )?;
        tx.commit()?;
        Ok(Self {
            remote,
            vault,
            rotations: Default::default(),
            changes: tokio::sync::broadcast::channel(128).0,
            work: Default::default(),
            event_key: events.map(|key| hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes())),
        })
    }
}
pub fn provider(s: &Site) -> Result<&Provider> {
    s.provider.as_ref().ok_or(UNAVAILABLE)
}

pub fn routes(production: bool) -> Router<Site> {
    let mut routes = Router::new()
        .route("/admin/oidc/login", get(login))
        .route("/admin/oidc/callback", get(callback));
    if production {
        routes = routes
            .route("/admin/oidc/browser/start", post(browser::start))
            .route("/admin/oidc/browser/complete", post(browser::complete))
            .route("/admin/oidc/logout/complete", post(logout::complete))
            .route("/admin/oidc/logout/callback", get(logout::returned))
            .route("/admin/oidc/backchannel", post(logout::backchannel))
            .route("/admin/oidc/events", post(events::receive));
    }
    routes.layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
}
fn cookie(name: &str, value: &str, seconds: i64) -> String {
    format!("{name}={value}; Path=/admin; Max-Age={seconds}; Secure; HttpOnly; SameSite=Lax")
}
fn cookie_id(headers: &HeaderMap, name: &str) -> Result<Option<String>> {
    let mut id = None;
    for item in headers.get_all(header::COOKIE).iter() {
        for part in item.to_str().map_err(|_| AUTH)?.split(';') {
            if let Some((key, v)) = part.trim().split_once('=')
                && key == name
            {
                if id.is_some() || !crate::signing::valid_digest(v) {
                    return Err(AUTH);
                }
                id = Some(sha(v));
            }
        }
    }
    Ok(id)
}
pub fn session(headers: &HeaderMap) -> Result<String> {
    cookie_id(headers, SESSION)?.ok_or(AUTH)
}

fn redirect(location: &str, cookies: &[String]) -> Result<Response> {
    let mut response = Redirect::to(location).into_response();
    for value in cookies {
        response
            .headers_mut()
            .append(header::SET_COOKIE, value.parse().map_err(|_| INTERNAL)?);
    }
    Ok(response)
}

pub fn failure(err: Error) -> Response {
    let (status, title, detail) = match err.0 {
        StatusCode::FORBIDDEN => (
            403,
            "无管理权限",
            "此账号当前没有分发站管理权限，请联系管理员。",
        ),
        StatusCode::UNAUTHORIZED => (401, "登录已失效", "请重新使用 DN7 ID 登录。"),
        StatusCode::BAD_REQUEST => (400, "登录请求无效", "请从管理后台重新发起登录。"),
        _ => (
            503,
            "认证服务暂不可用",
            "暂时无法核实管理员身份，请稍后重试。公开下载不受影响。",
        ),
    };
    let retry = if status == 403 {
        ""
    } else {
        "<a href=\"/admin/oidc/login\">重新登录</a>"
    };
    let html = format!(
        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
    <title>{title} · DN7</title><link rel="stylesheet" href="/assets/admin.css"></head><body><header class="bar"><div class="bar-content"><strong><img src="/assets/dn7.svg" width="34" height="34" alt=""><span>DN7 <b>分发管理</b></span></strong></div></header><main><section class="identity-error"><small>DN7 Distribution · {status}</small>
    <h1>{title}</h1><p>{detail}</p><div class="actions"><a href="/">返回首页</a>{retry}</div></section></main></body></html>"#
    );
    (StatusCode::from_u16(status).unwrap(), Html(html)).into_response()
}

#[derive(Serialize, Deserialize)]
struct LoginFlow {
    state: String,
    nonce: String,
    verifier: String,
}
impl LoginFlow {
    fn new() -> Result<(Self, PkceCodeChallenge)> {
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        Ok((
            Self {
                state: token()?,
                nonce: token()?,
                verifier: verifier.secret().clone(),
            },
            challenge,
        ))
    }
    fn fields<'a>(
        &'a self,
        callback: &'a str,
        challenge: &'a PkceCodeChallenge,
    ) -> Vec<(&'a str, &'a str)> {
        vec![
            ("response_type", "code"),
            ("redirect_uri", callback),
            ("scope", "openid"),
            ("state", &self.state),
            ("nonce", &self.nonce),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ]
    }
}

enum LoginSource {
    Redirect(Option<String>),
    Browser { browser: String, digest: String },
}
struct Flow {
    session: Option<String>,
    payload: Option<Vec<u8>>,
}
fn save_flow(
    s: &Site,
    kind: &str,
    state: &str,
    browser: &str,
    data: Flow,
    lifetime: i64,
) -> Result<()> {
    s.db(|db| {
        db.execute("DELETE FROM dn7_flows WHERE expires<=?", [now()])?;
        if db.query_row("SELECT count(*)>=4096 FROM dn7_flows", [], |r| {
            r.get::<_, bool>(0)
        })? {
            return Err(BUSY);
        }
        db.execute(
            "INSERT INTO dn7_flows VALUES(?,?,?,?,?,?)",
            params![
                sha(state),
                kind,
                browser,
                data.session,
                data.payload,
                now() + lifetime
            ],
        )?;
        Ok(())
    })
}
fn take_flow(s: &Site, kind: &str, state: &str, browser: &str) -> Result<Flow> {
    if !crate::signing::valid_digest(state) {
        return Err(AUTH);
    }
    s.db(|db| {
        db.query_row(
            "DELETE FROM dn7_flows WHERE state=? AND kind=? AND browser=? AND expires>?
             RETURNING session,payload",
            params![sha(state), kind, browser, now()],
            |r| {
                Ok(Flow {
                    session: r.get(0)?,
                    payload: r.get(1)?,
                })
            },
        )
        .optional()?
        .ok_or(AUTH)
    })
}

async fn login(State(s): State<Site>, headers: HeaderMap) -> Response {
    begin(&s, &headers).await.unwrap_or_else(failure)
}

async fn begin(s: &Site, headers: &HeaderMap) -> Result<Response> {
    let p = provider(s)?;
    let remote = &p.remote;
    browser::cancel(s, headers)?;
    remote.discover().await?;
    let browser = token()?;
    let (flow, challenge) = LoginFlow::new()?;
    let callback = format!("{}/admin/oidc/callback", remote.origin);
    let mut fields = flow.fields(&callback, &challenge);
    fields.push(("client_id", &remote.client));
    let target = remote
        .redirect("/oauth/authorize", &fields, "/authorize")
        .await?;
    let payload = p.vault.seal(&format!("login:{}", flow.state), &flow)?;
    save_flow(
        s,
        "login",
        &flow.state,
        &sha(&browser),
        Flow {
            session: None,
            payload: Some(payload),
        },
        600,
    )?;
    redirect(&target, &[cookie(LOGIN, &browser, 600)])
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    iss: String,
    code: Option<String>,
    error: Option<String>,
}
async fn callback(State(s): State<Site>, headers: HeaderMap, uri: axum::http::Uri) -> Response {
    let Ok(Query(q)) = Query::<Callback>::try_from_uri(&uri) else {
        return failure(MALFORMED);
    };
    if q.code.is_some() == q.error.is_some() {
        return failure(MALFORMED);
    }
    complete(&s, &headers, q).await.unwrap_or_else(failure)
}
async fn complete(s: &Site, headers: &HeaderMap, q: Callback) -> Result<Response> {
    let p = provider(s)?;
    let browser = cookie_id(headers, LOGIN)?.ok_or(AUTH)?;
    if q.iss != p.remote.issuer {
        return Err(AUTH);
    }
    let data = take_flow(s, "login", &q.state, &browser)?;
    if let Some(err) = q.error {
        return Err(if err == "access_denied" { DENIED } else { AUTH });
    }
    let flow: LoginFlow = p
        .vault
        .open(&format!("login:{}", q.state), data.payload.ok_or(AUTH)?)?;
    let session = finish_login(
        s,
        flow,
        q.code.ok_or(AUTH)?,
        LoginSource::Redirect(cookie_id(headers, SESSION)?),
    )
    .await?;
    redirect(
        "/admin/",
        &[cookie(SESSION, &session, MAX_SESSION), cookie(LOGIN, "", 0)],
    )
}

async fn finish_login(
    s: &Site,
    flow: LoginFlow,
    code: String,
    source: LoginSource,
) -> Result<String> {
    let p = provider(s)?;
    if code.is_empty() || code.len() > 1024 {
        return Err(AUTH);
    }
    let callback = format!("{}/admin/oidc/callback", p.remote.origin);
    let issued = p
        .remote
        .exchange(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &callback),
            ("code_verifier", &flow.verifier),
        ])
        .await?;
    let who = p
        .remote
        .identity(issued.id_token.as_deref().ok_or(AUTH)?, &flow.nonce)
        .await?;
    let access = p.approve(&who, &issued.access_token, false).await?;
    s.read(|db| access.check(db))?;
    let profile = p.remote.profile(&issued.access_token, &who.sub).await?;
    p.establish(s, &who, issued, &access, &profile, source)
}

pub(crate) use logout::admin_page as page;
