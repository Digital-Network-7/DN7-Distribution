//! The ID iframe and silent endpoint return the same short-lived opaque receipt.
//! The admin application itself never loads the cross-origin SDK.
use super::*;
use axum::extract::rejection::JsonRejection;
use reqwest::Method;
use rusqlite::Connection;

const GUEST: &str = "__Secure-dn7_guest";
const CSP: &str = "default-src 'none'; img-src 'self'; style-src 'self'; script-src 'self' https://id.dn7.cn/dn7-id.js; connect-src 'self' https://id.dn7.cn; frame-src https://id.dn7.cn; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

pub(super) fn supported(p: &Provider) -> bool {
    !p.debug()
        && url::Url::parse(&p.remote.origin).is_ok_and(|url| {
            url.scheme() == "https"
                && url.domain().is_some_and(|host| {
                    host != "id.dn7.cn" && (host == "dn7.cn" || host.ends_with(".dn7.cn"))
                })
        })
}

pub(super) fn page(h: &HeaderMap) -> Result<Response> {
    let mut r = (
        [(header::CONTENT_SECURITY_POLICY, CSP)],
        Html(crate::assets::SIGNIN),
    )
        .into_response();
    if cookie_id(h, GUEST)?.is_none() {
        r.headers_mut().append(
            header::SET_COOKIE,
            cookie(GUEST, &token()?, 600)
                .parse()
                .map_err(|_| INTERNAL)?,
        );
    }
    Ok(r)
}

pub(super) fn check_origin(p: &Provider, h: &HeaderMap) -> Result<()> {
    let mut origins = h.get_all(header::ORIGIN).iter();
    if !supported(p)
        || origins.next().and_then(|v| v.to_str().ok()) != Some(p.remote.origin.as_str())
        || origins.next().is_some()
    {
        return Err(DENIED);
    }
    Ok(())
}

fn guest(s: &Site, h: &HeaderMap) -> Result<String> {
    check_origin(provider(s)?, h)?;
    if cookie_id(h, SESSION)?.is_some() {
        return Err(CONFLICT);
    }
    cookie_id(h, GUEST)?.ok_or(AUTH)
}

fn opaque(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Start {
    action: String,
    screen_hint: String,
    #[serde(rename = "silent")]
    _silent: bool,
    dn7_watch: bool,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Ticket {
    origin: String,
    action: String,
    pub request: String,
    frame: String,
}

pub(super) async fn issue(
    remote: &Remote,
    action: &'static str,
    fields: &[(&str, &str)],
) -> Result<Ticket> {
    let ticket: Ticket = provider::json_body(
        remote
            .basic(Method::POST, "/api/v1/app/browser")
            .form(fields),
    )
    .await?;
    if ticket.action != action
        || ticket.origin != remote.origin
        || !opaque(&ticket.request)
        || ticket.frame
            != format!(
                "{}/embed/{action}?request={}",
                remote.issuer, ticket.request
            )
    {
        return Err(UNAVAILABLE);
    }
    Ok(ticket)
}

pub(super) async fn start(
    State(s): State<Site>,
    h: HeaderMap,
    input: std::result::Result<Json<Start>, JsonRejection>,
) -> Result<Response> {
    let browser = guest(&s, &h)?;
    let Json(options) = input.map_err(|_| MALFORMED)?;
    if options.action != "login" || options.screen_hint != "login" || options.dn7_watch {
        return Err(MALFORMED);
    }
    let p = provider(&s)?;
    let remote = &p.remote;
    remote.discover().await?;
    let (login, challenge) = LoginFlow::new()?;
    let callback = format!("{}/admin/oidc/callback", remote.origin);
    let mut fields = login.fields(&callback, &challenge);
    fields.extend([("action", "login"), ("screen_hint", "login")]);
    // Both attempts use one ticket. The SDK chooses whether to try silent first.
    let ticket = issue(remote, "login", &fields).await?;
    let key = format!("browser:{}", ticket.request);
    let payload = p.vault.seal(&key, &login)?;
    save_flow(
        &s,
        "login",
        &key,
        &browser,
        Flow {
            session: None,
            payload: Some(payload),
        },
        300,
    )?;
    Ok(Json(ticket).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    request: String,
    receipt: String,
}

impl Receipt {
    pub fn request(&self) -> Result<&str> {
        if !opaque(&self.request) || !opaque(&self.receipt) {
            return Err(MALFORMED);
        }
        Ok(&self.request)
    }

    pub async fn redeem<T: serde::de::DeserializeOwned>(&self, remote: &Remote) -> Result<T> {
        let response = provider::send(
            remote
                .basic(Method::POST, "/api/v1/app/browser/result")
                .form(&[("request", &self.request), ("receipt", &self.receipt)]),
        )
        .await?;
        // Expired or spent receipts are distinct from an outage or a bad client credential.
        if response.status() == StatusCode::BAD_REQUEST {
            return Err(AUTH);
        }
        provider::response_body(response).await
    }
}

#[derive(Deserialize)]
struct ResultCode {
    action: String,
    state: String,
    iss: String,
    code: String,
}

pub(super) async fn complete(
    State(s): State<Site>,
    h: HeaderMap,
    input: std::result::Result<Json<Receipt>, JsonRejection>,
) -> Result<Response> {
    let browser = guest(&s, &h)?;
    let Json(data) = input.map_err(|_| MALFORMED)?;
    let p = provider(&s)?;
    let key = format!("browser:{}", data.request()?);
    let digest = sha(&key);
    // Claim before external I/O. Failures never replay a one-use receipt.
    let payload = s.db(|db| {
        db.query_row(
            "UPDATE dn7_flows SET session=browser
            WHERE kind='login' AND state=? AND browser=? AND session IS NULL AND expires>?
            RETURNING payload",
            params![digest, browser, now()],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?
        .ok_or(AUTH)
    })?;
    let flow: LoginFlow = p.vault.open(&key, payload)?;
    let result: ResultCode = data.redeem(&p.remote).await?;
    if result.action != "login" || result.state != flow.state || result.iss != p.remote.issuer {
        return Err(AUTH);
    }
    let session = match finish_login(
        &s,
        flow,
        result.code,
        LoginSource::Browser { browser, digest },
    )
    .await
    {
        Err(e) if e.0 == DENIED.0 => {
            return Ok((e.0, Json(json!({"error":"access_denied"}))).into_response());
        }
        result => result?,
    };
    let mut r = StatusCode::NO_CONTENT.into_response();
    for value in [cookie(SESSION, &session, MAX_SESSION), cookie(GUEST, "", 0)] {
        r.headers_mut()
            .append(header::SET_COOKIE, value.parse().map_err(|_| INTERNAL)?);
    }
    Ok(r)
}

fn invalidate(db: &Connection, browser: &str) -> Result<()> {
    db.execute(
        "DELETE FROM dn7_flows WHERE kind='login' AND browser=?",
        [browser],
    )?;
    Ok(())
}

// In the same transaction that establishes the session, invalidate all sibling
// attempts, even receipts already being redeemed in a different browser tab.
pub(super) fn commit(db: &Connection, browser: &str, digest: &str) -> Result<()> {
    if db.execute(
        "DELETE FROM dn7_flows WHERE kind='login' AND state=? AND browser=?
                   AND session=browser AND expires>?",
        params![digest, browser, now()],
    )? != 1
    {
        return Err(AUTH);
    }
    invalidate(db, browser)
}

pub(super) fn cancel(s: &Site, h: &HeaderMap) -> Result<()> {
    if let Some(browser) = cookie_id(h, GUEST)? {
        s.db(|db| invalidate(db, &browser))?;
    }
    Ok(())
}
