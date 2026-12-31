//! DN7 ID v0.1.9 internal application endpoints. No automatic redirects or cookie jar.
use super::{Provider, Subject, UNAVAILABLE};
use crate::store::*;
use axum::http::{StatusCode, header};
use base64ct::{Base64, Base64UrlUnpadded as B64, Encoding};
use openidconnect::{
    AdditionalClaims, ClientId, IdToken, IssuerUrl, JsonWebKey, Nonce,
    core::{
        CoreGenderClaim, CoreIdTokenVerifier, CoreJsonWebKey, CoreJsonWebKeySet,
        CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm,
    },
};
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use uuid::Uuid;
use zeroize::Zeroizing;

const RS256: CoreJwsSigningAlgorithm = CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256;
const TTL: Duration = Duration::from_secs(300);
const LIMIT: usize = 256 * 1024;
pub(super) struct Remote {
    pub debug: bool,
    pub issuer: String,
    pub client: Zeroizing<String>,
    pub origin: String,
    basic: Zeroizing<String>,
    http: Client,
    discovery: Mutex<Option<Instant>>,
    keys: Mutex<Option<Keys>>,
}
struct Keys {
    fetched: Instant,
    values: Vec<CoreJsonWebKey>,
    missed: bool,
}

pub(super) async fn send(req: RequestBuilder) -> Result<reqwest::Response> {
    req.send().await.map_err(|_| UNAVAILABLE)
}
pub(super) async fn json_body<T: DeserializeOwned>(req: RequestBuilder) -> Result<T> {
    response_body(send(req).await?).await
}
pub(super) async fn response_body<T: DeserializeOwned>(mut res: reqwest::Response) -> Result<T> {
    let status = res.status();
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = res.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() + chunk.len() > LIMIT {
            return Err(UNAVAILABLE);
        }
        bytes.extend_from_slice(&chunk);
    }
    if status != StatusCode::OK {
        if matches!(
            status,
            StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            let err: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            match err["error"].as_str() {
                Some("access_denied") => return Err(DENIED),
                Some("invalid_grant") if err["dn7_reason"] == "access_denied" => {
                    return Err(DENIED);
                }
                Some("invalid_grant" | "invalid_token") => return Err(AUTH),
                _ => (),
            }
        }
        return Err(UNAVAILABLE);
    }
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)
}
fn scope_ok(scope: &str, debug: bool) -> bool {
    let has = |s: &str| scope.split_ascii_whitespace().any(|v| v == s);
    has("openid")
        && has("groups")
        && has("profile")
        && has("logout") != debug
        && (!debug
            || scope
                .split_ascii_whitespace()
                .all(|v| matches!(v, "openid" | "groups" | "profile")))
}
#[derive(Deserialize)]
pub(super) struct Issued {
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: Option<String>,
    pub expires_in: i64,
    token_type: String,
    scope: String,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
struct SessionClaim {
    sid: Uuid,
}
impl AdditionalClaims for SessionClaim {}
type IdentityToken = IdToken<
    SessionClaim,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJwsSigningAlgorithm,
>;

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
    kid: String,
    typ: String,
    crit: Option<Value>,
}
#[derive(Deserialize)]
pub(super) struct Profile {
    pub sub: String,
    id: i64,
    pub preferred_username: String,
    pub nickname: String,
    pub picture: Option<String>,
    pub email_verified: bool,
    pub mfa_enabled: bool,
}
pub(super) fn subject_id(sub: &str) -> Result<i64> {
    sub.parse::<i64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == sub)
        .ok_or(AUTH)
}

impl Remote {
    pub fn new(
        issuer: &str,
        origin: &str,
        client: Zeroizing<String>,
        secret: Zeroizing<String>,
        debug: bool,
    ) -> Result<Self> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5))
            .pool_idle_timeout(Duration::from_secs(75))
            .pool_max_idle_per_host(8)
            .no_proxy()
            .build()
            .map_err(|_| UNAVAILABLE)?;
        let escape =
            |v: &str| url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
        let joined = Zeroizing::new(format!("{}:{}", escape(&client), escape(&secret)));
        let basic = Zeroizing::new(format!(
            "Basic {}",
            Base64::encode_string(joined.as_bytes())
        ));
        Ok(Self {
            debug,
            issuer: issuer.into(),
            origin: origin.into(),
            client,
            basic,
            http,
            discovery: Mutex::default(),
            keys: Mutex::default(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.issuer)
    }
    pub fn basic(&self, method: reqwest::Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, self.url(path))
            .header(header::AUTHORIZATION, self.basic.as_str())
    }

    // Require the advertised internal endpoints to match the pinned issuer and
    // paths before sending credentials. Nothing follows a discovery-provided URL.
    pub async fn discover(&self) -> Result<()> {
        let mut guard = self.discovery.lock().await;
        if guard.is_some_and(|when| when.elapsed() < TTL) {
            return Ok(());
        }
        let doc: Value =
            json_body(self.http.get(self.url("/.well-known/openid-configuration"))).await?;
        for (key, path) in [
            ("issuer", ""),
            ("authorization_endpoint", "/oauth/authorize"),
            ("token_endpoint", "/oauth/token"),
            ("introspection_endpoint", "/oauth/introspect"),
            ("revocation_endpoint", "/oauth/revoke"),
            ("userinfo_endpoint", "/oauth/userinfo"),
            ("jwks_uri", "/oauth/jwks"),
            ("end_session_endpoint", "/logout"),
        ] {
            if doc[key] != self.url(path) {
                return Err(UNAVAILABLE);
            }
        }
        for (key, method) in [
            ("id_token_signing_alg_values_supported", "RS256"),
            ("response_types_supported", "code"),
            (
                "token_endpoint_auth_methods_supported",
                "client_secret_basic",
            ),
            ("code_challenge_methods_supported", "S256"),
        ] {
            if !doc[key]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == method))
            {
                return Err(UNAVAILABLE);
            }
        }
        if doc["backchannel_logout_supported"] != true {
            return Err(UNAVAILABLE);
        }
        *guard = Some(Instant::now());
        Ok(())
    }

    async fn key(&self, raw: &str, typ: &str) -> Result<CoreJsonWebKey> {
        let (header, _) = raw.split_once('.').ok_or(AUTH)?;
        let hdr: JwtHeader = serde_json::from_slice(&B64::decode_vec(header).map_err(|_| AUTH)?)
            .map_err(|_| AUTH)?;
        if hdr.alg != "RS256"
            || hdr.typ != typ
            || hdr.kid.is_empty()
            || hdr.kid.len() > 256
            || hdr.crit.is_some()
        {
            return Err(AUTH);
        }
        let find = |keys: &[CoreJsonWebKey]| -> Result<Option<CoreJsonWebKey>> {
            let mut matches = keys
                .iter()
                .filter(|k| k.key_id().is_some_and(|v| v.as_str() == hdr.kid));
            let key = matches.next().cloned();
            if matches.next().is_some() {
                return Err(UNAVAILABLE);
            }
            Ok(key)
        };
        self.discover().await?;
        let mut cache = self.keys.lock().await;
        if let Some(keys) = &*cache
            && keys.fetched.elapsed() < TTL
        {
            if let Some(key) = find(&keys.values)? {
                return Ok(key);
            }
            // Always attempt the first unknown kid. A subsequent miss during
            // the cooldown is temporary so ID can retry a legitimate logout.
            if keys.missed && keys.fetched.elapsed() < Duration::from_secs(2) {
                return Err(UNAVAILABLE);
            }
        }
        let set: CoreJsonWebKeySet = json_body(self.http.get(self.url("/oauth/jwks"))).await?;
        if set.keys().is_empty() {
            return Err(UNAVAILABLE);
        }
        let key = find(set.keys())?;
        *cache = Some(Keys {
            fetched: Instant::now(),
            values: set.keys().to_vec(),
            missed: key.is_none(),
        });
        key.ok_or(AUTH)
    }

    pub async fn identity(&self, raw: &str, nonce: &str) -> Result<Subject> {
        let key = self.key(raw, "JWT").await?;
        // Only public RSA verification keys are permitted, even for our confidential client.
        let verifier = CoreIdTokenVerifier::new_public_client(
            ClientId::new(self.client.to_string()),
            IssuerUrl::new(self.issuer.clone()).map_err(|_| UNAVAILABLE)?,
            CoreJsonWebKeySet::new(vec![key]),
        )
        .set_allowed_algs([RS256]);
        let jwt: IdentityToken = raw.parse().map_err(|_| AUTH)?;
        let claims = jwt
            .claims(&verifier, &Nonce::new(nonce.into()))
            .map_err(|_| AUTH)?;
        let sub = claims.subject().as_str();
        subject_id(sub)?;
        let sid = claims.additional_claims().sid;
        let iat = claims.issue_time().timestamp();
        let exp = claims.expiration().timestamp();
        if sid.is_nil()
            || claims.audiences().len() != 1
            || claims
                .authorized_party()
                .is_some_and(|c| c.as_str() != *self.client)
            || iat > now() + 30
            || exp <= iat
            || exp > iat.saturating_add(300)
        {
            return Err(AUTH);
        }
        Ok(Subject {
            sub: sub.to_owned(),
            sid,
        })
    }

    pub async fn redirect(
        &self,
        path: &str,
        fields: &[(&str, &str)],
        target: &str,
    ) -> Result<String> {
        let res = send(self.http.post(self.url(path)).form(fields)).await?;
        if res.status() != StatusCode::SEE_OTHER {
            return Err(UNAVAILABLE);
        }
        let loc = res
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or(UNAVAILABLE)?;
        if let Some(args) = loc.strip_prefix(&format!("{}/admin/oidc/callback?", self.origin)) {
            let values = url::form_urlencoded::parse(args.as_bytes())
                .collect::<std::collections::HashMap<_, _>>();
            if values.get("iss").is_some_and(|v| v == &self.issuer)
                && values.get("error").is_some_and(|v| v == "access_denied")
                && fields
                    .iter()
                    .any(|(k, v)| *k == "state" && values.get("state").is_some_and(|s| s == v))
            {
                return Err(DENIED);
            }
        }
        let ticket = loc
            .strip_prefix(&format!("{target}?request="))
            .ok_or(UNAVAILABLE)?;
        check_ticket(ticket)?;
        Ok(self.url(loc))
    }

    pub async fn exchange(&self, fields: &[(&str, &str)]) -> Result<Issued> {
        let data: Issued = json_body(
            self.basic(reqwest::Method::POST, "/oauth/token")
                .form(fields),
        )
        .await?;
        if !scope_ok(&data.scope, self.debug)
            || data.token_type != "Bearer"
            || !(1..=900).contains(&data.expires_in)
            || data.access_token.is_empty()
            || data.refresh_token.is_empty()
        {
            return Err(UNAVAILABLE);
        }
        Ok(data)
    }

    pub async fn profile(&self, access: &str, sub: &str) -> Result<Profile> {
        let p: Profile = json_body(
            self.http
                .get(self.url("/oauth/userinfo"))
                .bearer_auth(access),
        )
        .await?;
        if p.sub != sub
            || p.id != subject_id(sub)?
            || p.nickname.is_empty()
            || p.picture.as_ref().is_some_and(|v| {
                !v.strip_prefix(&self.url("/api/v1/avatars/"))
                    .is_some_and(|path| {
                        Uuid::parse_str(path).is_ok_and(|id| id.to_string() == path)
                    })
            })
        {
            return Err(AUTH);
        }
        Ok(p)
    }
}

fn check_ticket(v: &str) -> Result<()> {
    if !(1..=256).contains(&v.len())
        || !v
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

#[derive(Deserialize)]
struct Membership {
    id: Uuid,
}
#[derive(Deserialize)]
struct Decision {
    active: bool,
    iss: Option<String>,
    client_id: Option<String>,
    sub: Option<String>,
    sid: Option<Uuid>,
    exp: Option<i64>,
    scope: Option<String>,
    token_type: Option<String>,
    groups: Option<Vec<Membership>>,
    is_system_admin: Option<bool>,
}
impl Provider {
    pub(super) async fn approve(
        &self,
        who: &Subject,
        access: &str,
        activity: bool,
    ) -> Result<super::Access> {
        let mut form = vec![("token", access)];
        if activity {
            form.push(("activity", "true"));
        }
        let d: Decision = json_body(
            self.remote
                .basic(reqwest::Method::POST, "/oauth/introspect")
                .form(&form),
        )
        .await?;
        if !d.active {
            return Err(AUTH);
        }
        let exp = d.exp.ok_or(UNAVAILABLE)?;
        if d.iss.as_deref() != Some(&self.remote.issuer)
            || d.client_id.as_deref() != Some(&self.remote.client)
            || d.sub.as_ref() != Some(&who.sub)
            || d.sid != Some(who.sid)
            || d.token_type.as_deref() != Some("Bearer")
            || exp > now() + 930
            || !d
                .scope
                .as_deref()
                .is_some_and(|v| scope_ok(v, self.debug()))
        {
            return Err(UNAVAILABLE);
        }
        if exp <= now() {
            return Err(AUTH);
        }
        let is_system_admin = d.is_system_admin.ok_or(UNAVAILABLE)?;
        let groups = d
            .groups
            .ok_or(UNAVAILABLE)?
            .into_iter()
            .map(|g| g.id)
            .collect();
        if self.debug() && !is_system_admin {
            return Err(DENIED);
        }
        Ok(super::Access {
            is_system_admin,
            groups,
            exp,
        })
    }
}

impl Remote {
    pub async fn account_link(&self, access: &str, section: &str, state: &str) -> Result<String> {
        let output: Value = json_body(
            self.http
                .post(self.url("/api/v1/app/account-link"))
                .bearer_auth(access)
                .json(&serde_json::json!({"section":section,
                "return_uri":format!("{}/admin/",self.origin),"state":state})),
        )
        .await?;
        let url = output["url"].as_str().ok_or(UNAVAILABLE)?;
        check_ticket(
            url.strip_prefix(&self.url(&format!("/account/{section}?from=")))
                .ok_or(UNAVAILABLE)?,
        )?;
        Ok(url.to_owned())
    }

    pub async fn logout_token(&self, raw: &str) -> Result<(Subject, Uuid)> {
        let key = self.key(raw, "logout+jwt").await?;
        let (body, sig) = raw.rsplit_once('.').ok_or(AUTH)?;
        let (_, payload) = body.split_once('.').ok_or(AUTH)?;
        key.verify_signature(
            &RS256,
            body.as_bytes(),
            &B64::decode_vec(sig).map_err(|_| AUTH)?,
        )
        .map_err(|_| AUTH)?;
        let msg: Value = serde_json::from_slice(&B64::decode_vec(payload).map_err(|_| AUTH)?)
            .map_err(|_| AUTH)?;
        let sub = msg["sub"].as_str().ok_or(AUTH)?;
        subject_id(sub)?;
        let uuid = |name: &str| -> Result<Uuid> {
            Uuid::parse_str(msg[name].as_str().ok_or(AUTH)?)
                .ok()
                .filter(|v| !v.is_nil())
                .ok_or(AUTH)
        };
        let (sid, jti) = (uuid("sid")?, uuid("jti")?);
        let iat = msg["iat"].as_i64().ok_or(AUTH)?;
        let exp = msg["exp"].as_i64().ok_or(AUTH)?;
        if msg["iss"] != self.issuer
            || msg["aud"].as_str() != Some(&self.client)
            || msg.get("nonce").is_some()
            || msg["events"]["http://schemas.openid.net/event/backchannel-logout"]
                != serde_json::json!({})
            || iat > now() + 30
            || exp <= now()
            || exp <= iat
            || exp > iat.saturating_add(120)
        {
            return Err(AUTH);
        }
        Ok((
            Subject {
                sub: sub.into(),
                sid,
            },
            jti,
        ))
    }
}
