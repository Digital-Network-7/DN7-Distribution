//! RP-initiated logout, per-device back-channel logout and account center round trips.
use super::*;
use crate::auth::Admin;
use axum::{Extension, Form, http::Uri};
use rusqlite::Connection;

const LOGOUT: &str = "__Secure-dn7_logout";

#[derive(Deserialize)]
pub struct Options {
    mode: Option<String>,
}

pub async fn start(
    State(s): State<Site>,
    Extension(admin): Extension<Admin>,
    h: HeaderMap,
    Query(options): Query<Options>,
) -> Result<Response> {
    let who = admin.subject;
    let p = provider(&s)?;
    if p.debug() {
        return debug_logout(&s, p, &admin.id, &who).await;
    }
    if options.mode.as_deref() == Some("embed") && browser::supported(p) {
        browser::check_origin(p, &h)?;
        let tokens = p.credentials(&s, &admin.id).await?;
        // DN7 ID validates the origin against a registered login callback, even for logout.
        let callback = format!("{}/admin/oidc/callback", p.remote.origin);
        let ticket = browser::issue(
            &p.remote,
            "logout",
            &[
                ("action", "logout"),
                ("redirect_uri", &callback),
                ("token", &tokens.access),
            ],
        )
        .await?;
        let state = embedded_state(&ticket.request);
        let payload = p.vault.seal(&state, &who)?;
        save_flow(
            &s,
            "logout",
            &state,
            &admin.id,
            Flow {
                session: None,
                payload: Some(payload),
            },
            300,
        )?;
        return Ok(Json(ticket).into_response());
    }
    let tokens = p.credentials(&s, &admin.id).await?;
    let state = token()?;
    let browser = token()?;
    let target = format!("{}/admin/oidc/logout/callback", p.remote.origin);
    let url = p
        .remote
        .redirect(
            "/logout",
            &[
                ("id_token_hint", &tokens.hint),
                ("client_id", &p.remote.client),
                ("post_logout_redirect_uri", &target),
                ("state", &state),
            ],
            "/logout/confirm",
        )
        .await?;
    let data = p.vault.seal(&format!("logout:{state}"), &who)?;
    save_flow(
        &s,
        "logout",
        &state,
        &sha(&browser),
        Flow {
            session: Some(admin.id),
            payload: Some(data),
        },
        300,
    )?;
    Ok((
        [(header::SET_COOKIE, cookie(LOGOUT, &browser, 300))],
        Json(json!({"url":url})),
    )
        .into_response())
}

fn embedded_state(request: &str) -> String {
    sha(format!("embed-logout:{request}"))
}

#[derive(Deserialize)]
struct Outcome {
    action: String,
    ended: bool,
}

// A back-channel notice can arrive first. The initiating session cookie and
// one-use flow must still match, but its access token may already be revoked.
pub(super) async fn complete(
    State(s): State<Site>,
    h: HeaderMap,
    Json(receipt): Json<browser::Receipt>,
) -> Result<Response> {
    let p = provider(&s)?;
    browser::check_origin(p, &h)?;
    let id = session(&h)?;
    let state = embedded_state(receipt.request()?);
    let flow = take_flow(&s, "logout", &state, &id)?;
    let who: Subject = p.vault.open(&state, flow.payload.ok_or(AUTH)?)?;
    let result: Outcome = receipt.redeem(&p.remote).await?;
    if result.action != "logout" || !result.ended {
        return Err(AUTH);
    }
    s.db(|db| end(db, &who, &format!("embed:{state}")))?;
    p.signal(&who.sub, Some(who.sid));
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, cookie(SESSION, "", 0))],
    )
        .into_response())
}

// Debug has no end-session endpoint. Only revoke this application's token pair.
async fn debug_logout(s: &Site, p: &Provider, id: &str, who: &Subject) -> Result<Response> {
    let _guard = p.rotations.acquire(id).await?;
    let token = p.take_tokens(s, id, who)?;
    let result = provider::send(
        p.remote
            .basic(reqwest::Method::POST, "/oauth/revoke")
            .form(&[("token", token.access.as_str())]),
    )
    .await;
    let mut response = if result.is_ok_and(|r| r.status() == StatusCode::OK) {
        Json(json!({"url":"/"})).into_response()
    } else {
        UNAVAILABLE.into_response()
    };
    response.headers_mut().insert(
        header::SET_COOKIE,
        cookie(SESSION, "", 0).parse().map_err(|_| INTERNAL)?,
    );
    Ok(response)
}

#[derive(Deserialize)]
pub(super) struct LogoutReturn {
    state: String,
}
pub(super) async fn returned(State(s): State<Site>, h: HeaderMap, uri: Uri) -> Response {
    let Ok(Query(q)) = Query::<LogoutReturn>::try_from_uri(&uri) else {
        return failure(MALFORMED);
    };
    finish(&s, &h, &q.state).unwrap_or_else(failure)
}
fn finish(s: &Site, h: &HeaderMap, state: &str) -> Result<Response> {
    let p = provider(s)?;
    let browser = cookie_id(h, LOGOUT)?.ok_or(AUTH)?;
    let data = take_flow(s, "logout", state, &browser)?;
    let who: Subject = p
        .vault
        .open(&format!("logout:{state}"), data.payload.ok_or(AUTH)?)?;
    s.db(|db| end(db, &who, &format!("rp:{}", sha(state))))?;
    p.signal(&who.sub, Some(who.sid));
    let mut cookies = vec![cookie(LOGOUT, "", 0)];
    if cookie_id(h, SESSION)? == data.session {
        cookies.push(cookie(SESSION, "", 0));
    }
    redirect("/", &cookies)
}

// The binding also prevents an in-flight login from recreating a revoked session.
pub(super) fn end(db: &Connection, who: &Subject, jti: &str) -> Result<()> {
    if db.execute(
        "INSERT OR IGNORE INTO dn7_logouts VALUES(?,?,?)",
        params![jti, who.binding(), now() + 900],
    )? == 0
    {
        return Ok(());
    }
    if db.execute(
        "DELETE FROM dn7_sessions WHERE sid=? AND sub=?",
        params![who.sid.to_string(), who.sub],
    )? > 0
    {
        event(db, &who.actor(), "logout", "")?;
    }
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct Notice {
    logout_token: String,
}
pub(super) async fn backchannel(
    State(s): State<Site>,
    Form(data): Form<Notice>,
) -> Result<StatusCode> {
    let (who, jti) = provider(&s)?
        .remote
        .logout_token(&data.logout_token)
        .await
        .map_err(|e| if e.0 == AUTH.0 { MALFORMED } else { e })?;
    s.db(|db| end(db, &who, &format!("oidc:{jti}")))?;
    provider(&s)?.signal(&who.sub, Some(who.sid));
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    section: String,
}
pub async fn account(
    State(s): State<Site>,
    Extension(admin): Extension<Admin>,
    Json(data): Json<Section>,
) -> Reply {
    if !matches!(data.section.as_str(), "profile" | "security") {
        return Err(BAD);
    }
    let p = provider(&s)?;
    let tokens = p.credentials(&s, &admin.id).await?;
    let state = token()?;
    let url = p
        .remote
        .account_link(&tokens.access, &data.section, &state)
        .await?;
    save_flow(
        &s,
        "account",
        &state,
        &admin.id,
        Flow {
            session: None,
            payload: None,
        },
        1800,
    )?;
    Ok(Json(json!({"url":url})))
}

#[derive(Deserialize)]
struct AccountReturn {
    state: Option<String>,
    dn7_result: Option<String>,
}
pub(crate) async fn admin_page(s: &Site, h: &HeaderMap, uri: &Uri) -> Result<Response> {
    let Query(q) = Query::<AccountReturn>::try_from_uri(uri).map_err(|_| MALFORMED)?;
    let returning = q.state.is_some() || q.dn7_result.is_some();
    let Some(id) = cookie_id(h, SESSION)? else {
        if returning {
            return Err(AUTH);
        }
        if browser::supported(provider(s)?) {
            return browser::page(h);
        }
        return begin(s, h).await;
    };
    if returning {
        if provider(s)?.debug() {
            return Err(MALFORMED);
        }
        if !matches!(q.dn7_result.as_deref(), Some("done" | "cancelled")) {
            return Err(MALFORMED);
        }
        take_flow(s, "account", q.state.as_deref().ok_or(AUTH)?, &id)?;
    }
    let p = provider(s)?;
    let who = p.authorize(s, &id, false).await?;
    if returning {
        p.sync_profile(s, &id, &who.subject).await?;
        return redirect("/admin/", &[]);
    }
    let mut page = Html(crate::assets::ADMIN).into_response();
    if browser::supported(p) {
        page.headers_mut().insert(header::CONTENT_SECURITY_POLICY, axum::http::HeaderValue::from_static(
            "default-src 'none'; img-src 'self' https:; connect-src 'self'; style-src 'self'; script-src 'self'; frame-src https://id.dn7.cn/embed/logout; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"
        ));
    }
    Ok(page)
}
