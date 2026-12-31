//! The only network peer is an ephemeral loopback implementation of the v0.1.9 protocol.
use crate::store::{Site, now, sha, token};
use aws_lc_rs::{
    rand::SystemRandom,
    rsa::{KeyPair, KeySize},
    signature::{KeyPair as _, RSA_PKCS1_SHA256},
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use base64ct::{Base64, Base64UrlUnpadded as B64, Encoding};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

#[path = "../../tests/distribution/browser_login.rs"]
mod browser_login;
#[path = "../../tests/distribution/mod.rs"]
mod distribution;

// A first-party test origin, distinct from the production-only configuration guard.
const ORIGIN: &str = "https://dist-test.dn7.cn";
const SYSTEM_GROUP: &str = "e31ff304-f6ad-4976-9e1b-223ead7e675a";
const OPERATOR_GROUP: &str = "c14584b0-f557-4b3f-a305-37caefb22ab9";
const SECOND_GROUP: &str = "bef40470-64e9-4675-a13c-02e3e524e3ff";
const GROUP: &str = "cc18e08c-4585-463a-a5c2-a31b042318ce";
const SID: &str = "35dcd101-bf0f-40d0-bf4d-fea2c564d31a";
const SUB: &str = "9007199254741005";
const PEER_SUB: &str = "284105";
const PEER_SID: &str = "a7dd643b-711b-4dd0-b48e-daa4f5b91fbe";
const SCOPE: &str = "openid profile groups logout";
type Fields = HashMap<String, String>;
struct Mock {
    issuer: String,
    origin: String,
    debug: bool,
    revocations: AtomicUsize,
    directories: AtomicUsize,
    demote_on_lookup: AtomicBool,
    client: String,
    secret: String,
    events: String,
    key: KeyPair,
    kid: Mutex<String>,
    requests: AtomicUsize,
    checks: AtomicUsize,
    activity: AtomicUsize,
    rotations: AtomicUsize,
    hold_rotation: AtomicBool,
    rotating: tokio::sync::Notify,
    resume: tokio::sync::Notify,
    down: AtomicBool,
    login: Mutex<Fields>,
    browser_reply: Mutex<Value>,
    browser_ticket: Mutex<Value>,
    redemptions: AtomicUsize,
    decision: Mutex<Value>,
    grant: Mutex<Value>,
    logout: Mutex<Fields>,
    account: Mutex<Value>,
    receipts: Mutex<Vec<Fields>>,
    waiting: Mutex<Vec<Value>>,
    sid: Mutex<String>,
    nickname: Mutex<String>,
}

impl Mock {
    fn jwt(&self, typ: &str, claims: Value) -> String {
        let encode = |v: Value| B64::encode_string(v.to_string().as_bytes());
        let msg = format!(
            "{}.{}",
            encode(json!({"alg":"RS256","typ":typ,"kid":*self.kid.lock().unwrap()})),
            encode(claims)
        );
        let mut sig = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                msg.as_bytes(),
                &mut sig,
            )
            .unwrap();
        format!("{msg}.{}", B64::encode_string(&sig))
    }
    fn data(&self, action: &str) -> String {
        format!("{}/admin/oidc/{action}", self.origin)
    }
    fn field(&self, name: &str) -> String {
        self.login.lock().unwrap().get(name).unwrap().clone()
    }
    fn count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
    fn override_access(&self, patch: Value) {
        *self.decision.lock().unwrap() = patch;
    }
    fn subject(&self, peer: bool) -> (&'static str, String) {
        if peer {
            (PEER_SUB, PEER_SID.into())
        } else {
            (SUB, self.sid.lock().unwrap().clone())
        }
    }
    fn claims(&self, peer: bool) -> Value {
        let at = now();
        let (sub, sid) = self.subject(peer);
        let mut msg = json!({"iss":self.issuer,"sub":sub,"aud":self.client,"iat":at,"exp":at+300,
            "nonce":self.field("nonce"),"sid":sid});
        for (k, v) in self.grant.lock().unwrap().as_object().unwrap() {
            msg[k] = v.clone();
        }
        msg
    }
    fn access_claims(&self, peer: bool) -> Value {
        let mut claims = json!({"is_system_admin":true,"groups":[
            {"id":SYSTEM_GROUP,"name":"系统管理员"},{"id":GROUP,"name":"Operators"}
        ]});
        if !peer {
            let patch = self.decision.lock().unwrap();
            if patch["is_system_admin"] == false {
                claims["groups"] = json!([{"id":GROUP,"name":"Operators"}]);
            }
            for (key, value) in patch.as_object().unwrap() {
                if value.is_null() {
                    claims.as_object_mut().unwrap().remove(key);
                } else {
                    claims[key] = value.clone();
                }
            }
        }
        claims
    }
}

async fn id_service(State(id): State<Arc<Mock>>, req: Request) -> Response {
    id.requests.fetch_add(1, Ordering::SeqCst);
    if id.down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let (parts, body) = req.into_parts();
    let body = to_bytes(body, 65536).await.unwrap();
    let form: Fields = url::form_urlencoded::parse(&body).into_owned().collect();
    let path = parts.uri.path();
    let auth = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if matches!(
        path,
        "/oauth/token"
            | "/oauth/revoke"
            | "/api/v1/app/groups"
            | "/api/v1/app/browser"
            | "/api/v1/app/browser/result"
            | "/oauth/introspect"
            | "/oauth/events"
    ) && auth
        != format!(
            "Basic {}",
            Base64::encode_string(format!("{}:{}", id.client, id.secret).as_bytes())
        )
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let iss = &id.issuer;
    let scope = if id.debug {
        "openid profile groups"
    } else {
        SCOPE
    };
    if id.debug && path == "/api/v1/app/groups" {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid_client"})),
        )
            .into_response();
    }
    if id.debug
        && matches!(
            path,
            "/api/v1/app/account-link" | "/oauth/events" | "/logout"
        )
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let response = match path {
        "/.well-known/openid-configuration" => json!({"issuer":iss,
            "authorization_endpoint":format!("{iss}/oauth/authorize"),"token_endpoint":format!("{iss}/oauth/token"),
            "introspection_endpoint":format!("{iss}/oauth/introspect"),"userinfo_endpoint":format!("{iss}/oauth/userinfo"),
            "revocation_endpoint":format!("{iss}/oauth/revoke"),"end_session_endpoint":format!("{iss}/logout"),"jwks_uri":format!("{iss}/oauth/jwks"),
            "code_challenge_methods_supported":["S256"],"id_token_signing_alg_values_supported":["RS256"],
            "response_types_supported":["code"],"token_endpoint_auth_methods_supported":["client_secret_basic"],
            "backchannel_logout_supported":true,"subject_types_supported":["public"]}),
        "/oauth/jwks" => {
            let key = id.key.public_key();
            json!({"keys":[{"kty":"RSA","use":"sig","kid":*id.kid.lock().unwrap(),"alg":"RS256",
                "n":B64::encode_string(key.modulus().big_endian_without_leading_zero()),
                "e":B64::encode_string(key.exponent().big_endian_without_leading_zero())}]})
        }
        "/api/v1/app/groups" => {
            if parts.method != "GET" {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            id.directories.fetch_add(1, Ordering::SeqCst);
            if id.demote_on_lookup.swap(false, Ordering::SeqCst) {
                id.override_access(json!({"is_system_admin":false}));
            }
            json!({"items":[
                {"id":SYSTEM_GROUP,"name":"系统管理员"},
                {"id":OPERATOR_GROUP,"name":"DN7-ID 管理员"},
                {"id":SECOND_GROUP,"name":"发布组"},{"id":GROUP,"name":"Operators"}
            ]})
        }
        "/oauth/revoke"
            if parts.method == "POST"
                && matches!(
                    form.get("token").map(String::as_str),
                    Some("access-first" | "access-next")
                ) =>
        {
            id.revocations.fetch_add(1, Ordering::SeqCst);
            return StatusCode::OK.into_response();
        }
        "/api/v1/app/browser" if form.get("action").is_some_and(|v| v == "logout") => {
            if parts.method != "POST"
                || id.debug
                || form.len() != 3
                || form.get("redirect_uri") != Some(&id.data("callback"))
                || !matches!(
                    form.get("token").map(String::as_str),
                    Some("access-first" | "access-next")
                )
            {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let request = format!("L{}", &token().unwrap()[..42]);
            let mut ticket = json!({"action":"logout","origin":id.origin,"request":request,
                "frame":format!("{iss}/embed/logout?request={request}"),"private":"ignored"});
            for (k, v) in id.browser_ticket.lock().unwrap().as_object().unwrap() {
                ticket[k] = v.clone();
            }
            ticket
        }
        "/api/v1/app/browser" => {
            if parts.method != "POST"
                || id.debug
                || form["action"] != "login"
                || form["scope"] != "openid"
                || form["response_type"] != "code"
                || form["screen_hint"] != "login"
                || form["code_challenge_method"] != "S256"
                || form["redirect_uri"] != id.data("callback")
                || form["nonce"].len() < 32
                || form["state"].len() < 32
                || form.contains_key("client_secret")
                || form.contains_key("client_id")
                || form.contains_key("prompt")
                || form.contains_key("token")
            {
                return StatusCode::BAD_REQUEST.into_response();
            }
            *id.login.lock().unwrap() = form;
            let request = token().unwrap()[..43].to_owned();
            let mut ticket = json!({"action":"login","origin":id.origin,
                "frame":format!("{iss}/embed/login?request={request}"),"request":request,
                "unknown":"do-not-republish"});
            for (k, v) in id.browser_ticket.lock().unwrap().as_object().unwrap() {
                ticket[k] = v.clone();
            }
            ticket
        }
        "/api/v1/app/browser/result" => {
            id.redemptions.fetch_add(1, Ordering::SeqCst);
            if parts.method != "POST"
                || id.debug
                || form.len() != 2
                || form["request"].len() != 43
                || form["receipt"] != "r".repeat(43)
            {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let mut reply = if form["request"].starts_with('L') {
                json!({"action":"logout","ended":true})
            } else {
                json!({"action":"login","state":id.field("state"),"iss":iss,"code":"ok"})
            };
            for (k, v) in id.browser_reply.lock().unwrap().as_object().unwrap() {
                reply[k] = v.clone();
            }
            reply
        }
        "/oauth/authorize" => {
            if parts.method != "POST"
                || form.get("client_id") != Some(&id.client)
                || form["scope"] != "openid"
                || form["response_type"] != "code"
                || form["code_challenge_method"] != "S256"
                || form["redirect_uri"] != id.data("callback")
                || form.contains_key("client_secret")
            {
                return StatusCode::BAD_REQUEST.into_response();
            }
            *id.login.lock().unwrap() = form;
            return Redirect::to("/authorize?request=opaque-login").into_response();
        }
        "/oauth/token" => {
            if parts.method != "POST" {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            if form["grant_type"] == "authorization_code" {
                use sha2::{Digest, Sha256};
                if !matches!(form["code"].as_str(), "ok" | "peer")
                    || form["redirect_uri"] != id.data("callback")
                    || B64::encode_string(&Sha256::digest(form["code_verifier"].as_bytes()))
                        != id.field("code_challenge")
                {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({"error":"invalid_grant"})),
                    )
                        .into_response();
                }
                let peer = form["code"] == "peer";
                let (access, refresh) = if peer {
                    ("access-peer", "refresh-peer")
                } else {
                    ("access-first", "refresh-first")
                };
                json!({"access_token":access,"refresh_token":refresh,"expires_in":900,"token_type":"Bearer",
                    "scope":scope,"id_token":id.jwt("JWT",id.claims(peer))})
            } else {
                if form["grant_type"] != "refresh_token" || form["refresh_token"] != "refresh-first"
                {
                    return StatusCode::BAD_REQUEST.into_response();
                }
                id.rotations.fetch_add(1, Ordering::SeqCst);
                if id.hold_rotation.load(Ordering::SeqCst) {
                    id.rotating.notify_one();
                    id.resume.notified().await;
                }
                json!({"access_token":"access-next","refresh_token":"refresh-next","expires_in":900,"token_type":"Bearer","scope":scope})
            }
        }
        "/oauth/introspect" => {
            if parts.method != "POST"
                || !matches!(
                    form["token"].as_str(),
                    "access-first" | "access-next" | "access-peer"
                )
            {
                return StatusCode::BAD_REQUEST.into_response();
            }
            id.checks.fetch_add(1, Ordering::SeqCst);
            if form.get("activity").is_some_and(|v| v == "true") {
                id.activity.fetch_add(1, Ordering::SeqCst);
            }
            let peer = form["token"] == "access-peer";
            let (sub, sid) = id.subject(peer);
            let mut decision = json!({"active":true,"client_id":id.client,"iss":iss,"sub":sub,"sid":sid,
                "token_type":"Bearer","exp":now()+900,"scope":scope});
            decision
                .as_object_mut()
                .unwrap()
                .append(id.access_claims(peer).as_object_mut().unwrap());
            if decision["active"] == false {
                decision
                    .as_object_mut()
                    .unwrap()
                    .retain(|k, _| matches!(k.as_str(), "active" | "error"));
            }
            decision
        }
        "/oauth/userinfo" => {
            if !matches!(
                auth,
                "Bearer access-first" | "Bearer access-next" | "Bearer access-peer"
            ) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let peer = auth == "Bearer access-peer";
            let (sub, _) = id.subject(peer);
            let access = id.access_claims(peer);
            json!({"sub":sub,"id":sub.parse::<i64>().unwrap(),"nickname":*id.nickname.lock().unwrap(),"preferred_username":"operator",
                "is_system_admin":access["is_system_admin"],"groups":access["groups"],
                "picture":format!("{iss}/api/v1/avatars/{GROUP}"),"mfa_enabled":true,"email_verified":false})
        }
        "/logout" => {
            if form["client_id"] != id.client
                || form["post_logout_redirect_uri"] != id.data("logout/callback")
                || !form["id_token_hint"].contains('.')
            {
                return StatusCode::BAD_REQUEST.into_response();
            }
            *id.logout.lock().unwrap() = form;
            return Redirect::to("/logout/confirm?request=opaque-logout").into_response();
        }
        "/api/v1/app/account-link" => {
            if !auth.starts_with("Bearer access-") {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let payload: Value = serde_json::from_slice(&body).unwrap();
            let link = json!({"url":format!("{iss}/account/{}?from=opaque-profile",payload["section"].as_str().unwrap())});
            *id.account.lock().unwrap() = payload;
            link
        }
        "/oauth/events" if parts.method == "GET" => json!({"items":*id.waiting.lock().unwrap()}),
        "/oauth/events" => {
            id.receipts.lock().unwrap().push(form);
            json!({"ok":true})
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Json(response).into_response()
}

struct Fixture {
    dir: tempfile::TempDir,
    site: Site,
    id: Arc<Mock>,
    server: MockServer,
}
struct MockServer(tokio::task::JoinHandle<()>);
impl Drop for MockServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct Reply(StatusCode, HeaderMap, String);
impl Reply {
    #[track_caller]
    fn status(&self, status: u16) {
        assert_eq!(self.0.as_u16(), status);
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.2).unwrap()
    }
    fn cookie(&self) -> String {
        self.1
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().split(';').next().unwrap())
            .filter(|v| !v.ends_with('='))
            .collect::<Vec<_>>()
            .join("; ")
    }
    fn location(&self) -> &str {
        self.1[header::LOCATION].to_str().unwrap()
    }
}
impl Fixture {
    async fn new() -> Self {
        Self::environment(false).await
    }
    async fn environment(debug: bool) -> Self {
        Self::with_origin(
            debug,
            if debug {
                "https://localhost:8443"
            } else {
                ORIGIN
            },
        )
        .await
    }
    async fn with_origin(debug: bool, origin: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let id = Arc::new(Mock {
            issuer: issuer.clone(),
            origin: origin.into(),
            debug,
            revocations: 0.into(),
            directories: 0.into(),
            demote_on_lookup: false.into(),
            client: format!(
                "{}{}",
                if debug { "dn7_dev_" } else { "dn7_" },
                &token().unwrap()[..32]
            ),
            secret: token().unwrap(),
            events: token().unwrap(),
            kid: Mutex::new("current".into()),
            key: KeyPair::generate(KeySize::Rsa2048).unwrap(),
            requests: 0.into(),
            checks: 0.into(),
            activity: 0.into(),
            rotations: 0.into(),
            hold_rotation: false.into(),
            rotating: Default::default(),
            resume: Default::default(),
            down: false.into(),
            login: Mutex::default(),
            browser_ticket: json!({}).into(),
            browser_reply: json!({}).into(),
            redemptions: 0.into(),
            decision: json!({}).into(),
            grant: json!({}).into(),
            logout: Mutex::default(),
            account: Value::Null.into(),
            receipts: Mutex::default(),
            waiting: Mutex::default(),
            sid: Mutex::new(SID.to_string()),
            nickname: Mutex::new("运营员".into()),
        });
        let mock = Router::new().fallback(id_service).with_state(id.clone());
        let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        for (name, value) in [
            ("client", &id.client),
            ("secret", &id.secret),
            ("events", &id.events),
        ] {
            let file = dir.path().join(name);
            fs::write(&file, value).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        let path = dir.path().join("site.toml");
        let policy = if debug {
            "environment='debug'"
        } else {
            "event_secret_file='events'"
        };
        fs::write(&path,format!("[server]\nlisten='127.0.0.1:0'\npublic_origin='{}'\n[dn7_id]\nclient_id_file='client'\nclient_secret_file='secret'\n{policy}\n",id.origin)).unwrap();
        let cfg = crate::config::load(&path).unwrap();
        let site = crate::app::open(cfg.server, cfg.dn7_id, &issuer).unwrap();
        Self {
            dir,
            site,
            id,
            server: MockServer(server),
        }
    }
    fn reopen(self) -> Self {
        let Self {
            dir,
            site,
            id,
            server,
        } = self;
        site.close_for_restart();
        let cfg = crate::config::load(&dir.path().join("site.toml")).unwrap();
        let site = crate::app::open(cfg.server, cfg.dn7_id, &id.issuer).unwrap();
        Self {
            dir,
            site,
            id,
            server,
        }
    }
    async fn call(
        &self,
        method: &str,
        path: &str,
        cookie: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Reply {
        self.call_body(method, path, cookie, headers, Body::from(body.to_owned()))
            .await
    }
    async fn call_body(
        &self,
        method: &str,
        path: &str,
        cookie: &str,
        headers: &[(&str, &str)],
        body: Body,
    ) -> Reply {
        let (status, headers, body) = self.raw(method, path, cookie, headers, body).await;
        Reply(status, headers, String::from_utf8(body.to_vec()).unwrap())
    }
    async fn raw(
        &self,
        method: &str,
        path: &str,
        cookie: &str,
        headers: &[(&str, &str)],
        body: Body,
    ) -> (StatusCode, HeaderMap, axum::body::Bytes) {
        let local = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let conn = std::net::TcpStream::connect(local.local_addr().unwrap()).unwrap();
        let mut req = Request::builder()
            .uri(path)
            .method(method)
            .header(header::HOST, self.id.origin.trim_start_matches("https://"))
            .extension(crate::app::Disconnect(Arc::new(conn)))
            .extension(ConnectInfo(
                "127.0.0.1:63789".parse::<std::net::SocketAddr>().unwrap(),
            ));
        if !cookie.is_empty() {
            req = req.header(header::COOKIE, cookie);
        }
        if path.starts_with("/admin/api/") {
            req = req.header("X-DN7-Admin", "1");
        }
        for (k, v) in headers {
            req = req.header(*k, *v)
        }
        let res = crate::app::router(self.site.clone())
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let (parts, body) = res.into_parts();
        let body = to_bytes(body, 4_000_000).await.unwrap();
        for key in [&self.id.client, &self.id.secret, &self.id.events] {
            assert!(
                !body.windows(key.len()).any(|word| word == key.as_bytes())
                    && !parts
                        .headers
                        .values()
                        .any(|v| v.to_str().is_ok_and(|s| s.contains(key)))
            );
        }
        (parts.status, parts.headers, body)
    }
    async fn get(&self, path: &str, cookie: &str) -> Reply {
        self.call("GET", path, cookie, &[], "").await
    }
    async fn set_groups(&self, cookie: &str, groups: &[&str]) -> Reply {
        self.call(
            "PUT",
            "/admin/api/settings/access",
            cookie,
            &[
                ("content-type", "application/json"),
                ("origin", self.id.origin.as_str()),
            ],
            &json!({"groups":groups}).to_string(),
        )
        .await
    }
    async fn post(&self, path: &str, cookie: &str, body: Value) -> Reply {
        self.call(
            "POST",
            path,
            cookie,
            &[
                ("content-type", "application/json"),
                ("origin", self.id.origin.as_str()),
                ("x-dn7-activity", "1"),
            ],
            &body.to_string(),
        )
        .await
    }
    fn callback(&self, args: &str) -> String {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("state", &self.id.field("state"))
            .append_pair("iss", &self.id.issuer)
            .finish();
        format!("/admin/oidc/callback?{query}&{args}")
    }
    async fn start(&self) -> String {
        let start = self.get("/admin/oidc/login", "").await;
        start.status(303);
        assert_eq!(
            start.location(),
            format!("{}/authorize?request=opaque-login", self.id.issuer)
        );
        start.cookie()
    }
    async fn login(&self) -> String {
        self.login_with_code("ok").await
    }
    async fn login_with_code(&self, code: &str) -> String {
        let browser = self.start().await;
        let complete = self
            .get(&self.callback(&format!("code={code}")), &browser)
            .await;
        complete.status(303);
        assert_eq!(complete.location(), "/admin/");
        let cookie = complete.cookie();
        assert!(!cookie.is_empty());
        cookie
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sso_is_bound_to_the_browser_and_live_access_policy() {
    let f = Fixture::new().await;
    for path in [
        "/",
        "/healthz",
        "/demo/latest.json",
        "/.well-known/dn7-distribution.json",
        "/demo/v1.0.0/app",
    ] {
        assert_ne!(f.get(path, "").await.0, StatusCode::UNAUTHORIZED);
    }
    f.get("/admin/api/me", "").await.status(401);
    for (method, path) in [
        ("POST", "/admin/api/login"),
        ("POST", "/admin/api/password"),
        ("PUT", "/admin/api/account"),
    ] {
        f.call(
            method,
            path,
            "dn7_session=old",
            &[("content-type", "application/json")],
            "{}",
        )
        .await
        .status(404);
    }
    assert_eq!(f.id.count(), 0);
    let start = f.get("/admin/oidc/login", "").await;
    start.status(303);
    let url = f.callback("code=ok");
    f.get(&url, "").await.status(401);
    let response = f.get(&url, &start.cookie()).await;
    response.status(303);
    let session = response.cookie();
    assert!(!session.contains("access-first") && !session.contains("refresh-first"));
    let header = response
        .1
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap())
        .find(|s| s.starts_with(&session))
        .unwrap();
    assert!(
        header.contains("Secure")
            && header.contains("HttpOnly")
            && header.contains("SameSite=Lax")
            && !header.contains("Domain=")
    );
    f.get(&url, &start.cookie()).await.status(401);
    let admin = f.get("/admin/", &session).await;
    admin.status(200);
    assert!(admin.2.contains("data-auth=\"dn7_id\"") && !admin.2.contains("账号与密码"));
    let script = f.get("/assets/admin.js", "").await;
    script.status(200);
    for legacy in [
        "api('/login'",
        "api('/account'",
        "type=\"password\"",
        "账号与密码",
    ] {
        assert!(
            !script.2.contains(legacy),
            "obsolete console control {legacy}"
        );
    }
    assert!(script.2.contains("/settings/access"));
    assert!(script.2.contains("搜索身份组"));
    assert!(script.2.contains("退出调试"));
    assert!(admin.2.contains("data-tab=\"projects\"") && !admin.2.contains("rail-art"));
    let me = f.get("/admin/api/me", &session).await;
    me.status(200);
    assert_eq!(me.json()["id"], SUB);
    assert_eq!(me.json()["nickname"], "运营员");
    assert_eq!(me.json()["is_system_admin"], true);
    assert!(me.json().get("super_admin").is_none());
    assert!(me.json().get("admin").is_none());
    assert_eq!(f.id.activity.load(Ordering::SeqCst), 0);
    assert_eq!(f.id.checks.load(Ordering::SeqCst), 3);
    f.site
        .read(|db| {
            let data: Vec<u8> =
                db.query_row("SELECT tokens FROM dn7_sessions", [], |r| r.get(0))?;
            assert!(!String::from_utf8_lossy(&data).contains("access-first"));
            assert_eq!(
                db.query_row("SELECT nickname FROM dn7_users", [], |r| r
                    .get::<_, String>(0))?,
                "运营员"
            );
            assert_eq!(
                db.query_row("SELECT client_digest FROM auth_policy", [], |r| r
                    .get::<_, String>(0))?,
                sha(&f.id.client[..])
            );
            Ok(())
        })
        .unwrap();
    assert!(f.dir.path().join("data/session.key").is_file());
    f.id.override_access(
        json!({"is_system_admin":false,"groups":[{"id":SID,"name":"系统管理员"}]}),
    );
    f.get("/admin/api/me", &session).await.status(403);
    let denied = f.get("/admin/", &session).await;
    denied.status(403);
    assert!(denied.2.contains("返回首页") && !denied.1.contains_key("location"));
    f.id.override_access(json!({}));
    f.get("/admin/api/me", &session).await.status(200);
    f.id.down.store(true, Ordering::SeqCst);
    f.get("/admin/api/projects", &session).await.status(503);
    f.get("/admin/", &session).await.status(503);
    f.get("/", "").await.status(200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inactive_tokens_end_the_session_even_with_an_obsolete_denial_hint() {
    let f = Fixture::new().await;
    let session = f.login().await;
    f.id.override_access(json!({"active":false,"error":"access_denied"}));
    f.get("/admin/api/projects", &session).await.status(401);
    f.id.override_access(json!({}));
    f.get("/admin/api/me", &session).await.status(401);
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_callbacks_show_a_safe_return_instead_of_echoing_input() {
    let f = Fixture::new().await;
    for path in [
        "/admin/oidc/callback?code=discard",
        "/admin/oidc/logout/callback?state=first&state=discard",
    ] {
        let res = f.get(path, "").await;
        res.status(400);
        assert!(res.2.contains("返回首页"));
        assert!(!res.2.contains("discard"));
        assert!(!res.1.contains_key(header::LOCATION));
    }
    assert_eq!(f.id.count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_or_denied_authorizations_never_start_a_session() {
    let f = Fixture::new().await;
    let cookie = f.start().await;
    let denied = f.get(&f.callback("error=access_denied"), &cookie).await;
    denied.status(403);
    assert!(!denied.1.contains_key("location"));
    let cookie = f.start().await;
    f.get(&f.callback("code=ok&iss=invalid"), &cookie)
        .await
        .status(400);
    for patch in [
        json!({"nonce":"wrong"}),
        json!({"aud":"other"}),
        json!({"iss":"incorrect"}),
        json!({"exp":now()-10}),
        json!({"iat":now()+90}),
        json!({"sub":"invalid"}),
        json!({"sid":"unknown"}),
    ] {
        *f.id.grant.lock().unwrap() = patch;
        let cookie = f.start().await;
        f.get(&f.callback("code=ok"), &cookie).await.status(401);
    }
    *f.id.grant.lock().unwrap() = json!({});
    f.id.override_access(json!({"is_system_admin":false,"groups":[]}));
    let cookie = f.start().await;
    f.get(&f.callback("code=ok"), &cookie).await.status(403);
    assert_eq!(
        f.site
            .read(
                |db| Ok(db.query_row("SELECT count(*) FROM dn7_sessions", [], |r| r
                    .get::<_, i64>(0))?)
            )
            .unwrap(),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn each_request_checks_fresh_permissions_but_rotation_is_shared() {
    let f = Fixture::new().await;
    let session = f.login().await;
    f.site
        .db(|db| {
            db.execute("UPDATE dn7_sessions SET token_expires=0", [])?;
            Ok(())
        })
        .unwrap();
    let results =
        futures_util::future::join_all((0..8).map(|_| f.get("/admin/api/me", &session))).await;
    for r in results {
        r.status(200);
    }
    assert_eq!(f.id.rotations.load(Ordering::SeqCst), 1);
    assert_eq!(f.id.checks.load(Ordering::SeqCst), 9);
    for patch in [
        json!({"iss":"https://other.example"}),
        json!({"client_id":"other"}),
        json!({"sid":GROUP}),
        json!({"sub":"2"}),
        json!({"scope":"openid"}),
        json!({"exp":now()-10}),
    ] {
        f.id.override_access(patch);
        assert!(!f.get("/admin/api/me", &session).await.0.is_success());
    }
    f.id.override_access(json!({"active":false}));
    f.get("/admin/api/me", &session).await.status(401);
    f.id.override_access(json!({}));
    f.get("/admin/api/me", &session).await.status(401);
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_actions_are_attributed_and_automation_does_not_depend_on_id() {
    let f = Fixture::new().await;
    let session = f.login().await;
    f.call(
        "POST",
        "/admin/api/projects",
        &session,
        &[
            ("origin", "https://other.example"),
            ("content-type", "application/json"),
        ],
        "{}",
    )
    .await
    .status(403);
    f.post(
        "/admin/api/projects",
        &session,
        json!({"slug":"demo","name":"Demo"}),
    )
    .await
    .status(201);
    assert_eq!(f.id.activity.load(Ordering::SeqCst), 1);
    let key = f
        .post(
            "/admin/api/keys",
            &session,
            json!({"project":"demo","name":"CI"}),
        )
        .await
        .json();
    let bearer = format!("Bearer {}", key["key"].as_str().unwrap());
    let headers = [
        ("authorization", bearer.as_str()),
        ("content-type", "application/json"),
    ];
    f.call("GET", "/admin/api/releases", "", &headers, "")
        .await
        .status(401);
    f.get("/api/v1/releases", &session).await.status(401);
    let mut input = json!({"version":"v1.0.0","files":[{"bytes":3,"path":"app-linux-x86_64","sha256":sha("abc")}]});
    f.id.down.store(true, Ordering::SeqCst);
    let count = f.id.count();
    let batch = f
        .call("POST", "/api/v1/releases", "", &headers, &input.to_string())
        .await;
    batch.status(201);
    let batch = batch.json();
    let id = batch["id"].as_str().unwrap();
    let file = batch["files"][0]["id"].as_str().unwrap();
    f.call(
        "PUT",
        &format!("/api/v1/releases/{id}/files/{file}"),
        "",
        &headers,
        "abc",
    )
    .await
    .status(200);
    f.call(
        "POST",
        &format!("/api/v1/releases/{id}/publish"),
        "",
        &headers,
        "",
    )
    .await
    .status(200);
    let result = f.get("/demo/latest.json?os=linux&arch=x86_64", "").await;
    result.status(200);
    assert_eq!(result.json()["version"], "v1.0.0");
    assert_eq!(f.get("/demo/v1.0.0/app-linux-x86_64", "").await.2, "abc");
    let home = f.get("/", "").await;
    home.status(200);
    assert!(home.2.contains(r#"href="/demo/latest/""#));
    assert!(home.2.contains("v1.0.0") && home.2.contains("Linux"));
    assert!(!home.2.contains("/admin/"));
    let versions = f.get("/demo/", "").await;
    assert!(
        versions.2.contains("latest")
            && versions.2.contains("preview")
            && versions.2.contains("stable")
    );
    assert!(versions.2.contains(r#"data-bytes="3""#));
    let directory = f.get("/demo/v1.0.0/", "").await;
    directory.status(200);
    assert!(directory.2.contains("Linux") && directory.2.contains("x86_64"));
    assert!(directory.2.contains(&sha("abc")) && directory.2.contains("SHA-256"));
    assert_eq!(f.id.count(), count);
    f.id.down.store(false, Ordering::SeqCst);
    input["project"] = json!("demo");
    input["version"] = json!("v2.0.0");
    let batch = f.post("/admin/api/releases", &session, input).await.json();
    let id = batch["id"].as_str().unwrap();
    let file = batch["files"][0]["id"].as_str().unwrap();
    f.call(
        "PUT",
        &format!("/admin/api/releases/{id}/files/{file}"),
        &session,
        &[],
        "abc",
    )
    .await
    .status(200);
    f.post(
        &format!("/admin/api/releases/{id}/publish"),
        &session,
        json!({}),
    )
    .await
    .status(200);
    f.call(
        "PUT",
        &format!("/admin/api/releases/{id}/channel"),
        &session,
        &[("content-type", "application/json")],
        r#"{"channel":"preview"}"#,
    )
    .await
    .status(200);
    f.site
        .read(|db| {
            let op = format!("dn7_id:{SUB}");
            for action in [
                "project_created",
                "key_created",
                "staged",
                "uploaded",
                "published",
                "channel_changed",
            ] {
                assert_eq!(
                    db.query_row(
                        "SELECT actor FROM events WHERE action=? ORDER BY id DESC LIMIT 1",
                        [action],
                        |r| r.get::<_, String>(0)
                    )?,
                    op,
                    "{action}"
                );
            }
            assert_eq!(
                db.query_row(
                    "SELECT actor FROM events WHERE action='published' ORDER BY id LIMIT 1",
                    [],
                    |r| r.get::<_, String>(0)
                )?,
                key["id"]
            );
            assert_eq!(
                db.query_row("SELECT owner FROM releases WHERE id=?", [id], |r| r
                    .get::<_, String>(0))?,
                "admin"
            );
            Ok(())
        })
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_membership_during_manual_upload_prevents_accepting_the_file() {
    let f = Fixture::new().await;
    let session = f.login().await;
    f.post(
        "/admin/api/projects",
        &session,
        json!({"slug":"manual","name":"Manual"}),
    )
    .await
    .status(201);
    let batch = f
        .post(
            "/admin/api/releases",
            &session,
            json!({
                "project":"manual","version":"v3.0.0",
                "files":[{"bytes":3,"path":"test","sha256":sha("abc")}]
            }),
        )
        .await
        .json();
    let id = batch["id"].as_str().unwrap();
    let file = batch["files"][0]["id"].as_str().unwrap();
    let path = format!("/admin/api/releases/{id}/files/{file}");
    let provider = f.id.clone();
    let data = async_stream::stream! {
        yield Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"a"));
        provider.override_access(json!({"is_system_admin":false,"groups":[]}));
        yield Ok(axum::body::Bytes::from_static(b"bc"));
    };
    let before = f.id.checks.load(Ordering::SeqCst);
    f.call_body("PUT", &path, &session, &[], Body::from_stream(data))
        .await
        .status(403);
    assert_eq!(f.id.checks.load(Ordering::SeqCst), before + 2);
    assert!(
        !f.dir
            .path()
            .join("data/staging")
            .join(id)
            .join(file)
            .exists()
    );
    f.site
        .read(|db| {
            assert!(
                !db.query_row("SELECT ready FROM files WHERE id=?", [file], |r| r
                    .get::<_, bool>(0))?
            );
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM events WHERE action='uploaded'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                0
            );
            Ok(())
        })
        .unwrap();
    f.id.override_access(json!({}));
    f.call("PUT", &path, &session, &[], "abc").await.status(200);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_and_automatic_checks_never_extend_the_id_session() {
    let f = Fixture::new().await;
    let session = f.login().await;
    f.call(
        "GET",
        "/admin/api/me",
        &session,
        &[("x-dn7-activity", "1")],
        "",
    )
    .await
    .status(200);
    assert_eq!(f.id.activity.load(Ordering::SeqCst), 0);
    f.id.override_access(json!({"exp":now()-1}));
    f.get("/admin/api/me", &session).await.status(401);
    f.id.override_access(json!({}));
    f.get("/admin/api/me", &session).await.status(401);
    assert_eq!(f.id.rotations.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_logout_signing_key_is_refetched_even_with_a_warm_cache() {
    let f = Fixture::new().await;
    let session = f.login().await;
    *f.id.kid.lock().unwrap() = "next".into();
    let jwt = f.id.jwt("logout+jwt", logout_claims(&f.id));
    let requests = f.id.count();
    f.backchannel(&jwt).await.status(200);
    assert_eq!(f.id.count(), requests + 1);
    f.get("/admin/api/me", &session).await.status(401);
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_preserves_encrypted_sessions_and_prevents_rebinding() {
    let mut f = Fixture::new().await;
    let session = f.login().await;
    let raw = session.split_once('=').unwrap().1;
    f.site
        .read(|db| {
            let digest = db.query_row("SELECT digest FROM dn7_sessions", [], |r| {
                r.get::<_, String>(0)
            })?;
            assert_eq!(digest, sha(raw));
            Ok(())
        })
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(f.dir.path().join("data/session.key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    f = f.reopen();
    let before = f.id.checks.load(Ordering::SeqCst);
    f.get("/admin/api/me", &session).await.status(200);
    assert_eq!(f.id.checks.load(Ordering::SeqCst), before + 1);
    fs::write(
        f.dir.path().join("client"),
        format!("dn7_{}", &token().unwrap()[..32]),
    )
    .unwrap();
    f = f.reopen();
    f.get("/admin/api/me", &session).await.status(503);
    f.get("/admin/", "").await.status(503);
    f.get("/", "").await.status(200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mistyped_client_can_be_corrected_before_the_first_authenticated_binding() {
    let f = Fixture::new().await;
    let bound = f
        .site
        .read(|db| {
            Ok(
                db.query_row("SELECT client_digest FROM auth_policy", [], |r| {
                    r.get::<_, Option<String>>(0)
                })?,
            )
        })
        .unwrap();
    assert!(bound.is_none());
    fs::write(
        f.dir.path().join("client"),
        format!("dn7_{}", &token().unwrap()[..32]),
    )
    .unwrap();
    let f = f.reopen();
    f.get("/admin/oidc/login", "").await.status(503);
    fs::write(f.dir.path().join("client"), &f.id.client).unwrap();
    let f = f.reopen();
    let session = f.login().await;
    f.get("/admin/api/me", &session).await.status(200);
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_sync_waits_for_a_concurrent_rotation() {
    let f = Fixture::new().await;
    let session = f.login().await;
    let digest = sha(session.split_once('=').unwrap().1);
    let p = super::provider(&f.site).unwrap();
    let who = p.authorize(&f.site, &digest, false).await.unwrap();
    f.site
        .db(|db| {
            db.execute("UPDATE dn7_sessions SET token_expires=0", [])?;
            Ok(())
        })
        .unwrap();
    f.id.hold_rotation.store(true, Ordering::SeqCst);
    let check = f.get("/admin/api/me", &session);
    let update = async {
        f.id.rotating.notified().await;
        *f.id.nickname.lock().unwrap() = "New name".into();
        let pending = p.sync_profile(&f.site, &digest, &who.subject);
        tokio::pin!(pending);
        assert!(futures_util::poll!(&mut pending).is_pending());
        f.id.resume.notify_one();
        pending.await.unwrap();
    };
    let (checked, _) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(check, update)
    })
    .await
    .unwrap();
    checked.status(200);
    assert_eq!(
        f.get("/admin/api/me", &session).await.json()["nickname"],
        "New name"
    );
    assert_eq!(f.id.rotations.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn revocation_wins_while_the_provider_is_rotating_and_db_writes_can_proceed() {
    let f = Fixture::new().await;
    let session = f.login().await;
    f.site
        .db(|db| {
            db.execute("UPDATE dn7_sessions SET token_expires=0", [])?;
            Ok(())
        })
        .unwrap();
    f.id.hold_rotation.store(true, Ordering::SeqCst);
    let check = f.get("/admin/api/me", &session);
    let revoke = async {
        f.id.rotating.notified().await;
        f.notify(&notice(
            "bf05fc99-31d1-4824-9cda-ba053772c553",
            "session.revoked",
            json!({"sid":SID}),
        ))
        .await;
        f.id.resume.notify_one();
    };
    let (checked, _) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(check, revoke)
    })
    .await
    .unwrap();
    checked.status(401);
    f.get("/admin/api/me", &session).await.status(401);
}

fn logout_claims(id: &Mock) -> Value {
    let at = now();
    json!({"iss":id.issuer,"aud":id.client,"sub":SUB,"sid":SID,"iat":at,"exp":at+120,
        "jti":"4829628c-9d19-433e-824e-37932d542543",
        "events":{"http://schemas.openid.net/event/backchannel-logout":{}}})
}
impl Fixture {
    async fn backchannel(&self, jwt: &str) -> Reply {
        self.call(
            "POST",
            "/admin/oidc/backchannel",
            "",
            &[("content-type", "application/x-www-form-urlencoded")],
            &format!("logout_token={jwt}"),
        )
        .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn backchannel_and_rp_logout_only_end_the_selected_device() {
    let f = Fixture::new().await;
    let first = f.login().await;
    let logout = f.post("/admin/api/logout", &first, json!({})).await;
    logout.status(200);
    assert_eq!(
        logout.json()["url"],
        format!("{}/logout/confirm?request=opaque-logout", f.id.issuer)
    );
    let state = f.id.logout.lock().unwrap()["state"].clone();
    let cb = format!("/admin/oidc/logout/callback?state={state}");
    f.get(&cb, "").await.status(401);
    f.get("/admin/api/me", &first).await.status(200);
    for patch in [
        json!({"nonce":null}),
        json!({"aud":"other"}),
        json!({"events":{}}),
        json!({"iss":"other"}),
        json!({"exp":now()-3}),
        json!({"iat":now()+90}),
    ] {
        let mut claims = logout_claims(&f.id);
        for (k, v) in patch.as_object().unwrap() {
            claims[k] = v.clone();
        }
        f.backchannel(&f.id.jwt("logout+jwt", claims))
            .await
            .status(400);
    }
    f.backchannel(&f.id.jwt("JWT", logout_claims(&f.id)))
        .await
        .status(400);
    let signed = f.id.jwt("logout+jwt", logout_claims(&f.id));
    f.backchannel(&format!("{signed}bad")).await.status(400);
    f.get("/admin/api/me", &first).await.status(200);
    *f.id.sid.lock().unwrap() = GROUP.into();
    let second = f.login().await;
    for _ in 0..2 {
        f.backchannel(&signed).await.status(200);
    }
    f.get("/admin/api/me", &first).await.status(401);
    f.get("/admin/api/me", &second).await.status(200);
    let browser = format!("{}; {}", logout.cookie(), first);
    let done = f.get(&cb, &browser).await;
    done.status(303);
    assert_eq!(done.location(), "/");
    f.get(&cb, &browser).await.status(401);
    f.get("/admin/api/me", &second).await.status(200);
    let logout = f.post("/admin/api/logout", &second, json!({})).await;
    let second_state = f.id.logout.lock().unwrap()["state"].clone();
    let browser = format!("{}; {}", logout.cookie(), second);
    f.get(
        &format!("/admin/oidc/logout/callback?state={second_state}"),
        &browser,
    )
    .await
    .status(303);
    f.get("/admin/api/me", &second).await.status(401);
}

#[tokio::test(flavor = "multi_thread")]
async fn account_links_return_to_the_bound_session_and_fetch_current_profile() {
    let f = Fixture::new().await;
    let session = f.login().await;
    for section in ["security", "profile"] {
        let response = f
            .post(
                "/admin/api/account-link",
                &session,
                json!({"section":section}),
            )
            .await;
        response.status(200);
        assert_eq!(
            response.json()["url"],
            format!("{}/account/{section}?from=opaque-profile", f.id.issuer)
        );
        let doc = f.id.account.lock().unwrap().clone();
        assert_eq!(doc["return_uri"], format!("{ORIGIN}/admin/"));
        let cb = format!(
            "/admin/?state={}&dn7_result=done",
            doc["state"].as_str().unwrap()
        );
        *f.id.nickname.lock().unwrap() = "新昵称".into();
        let returned = f.get(&cb, &session).await;
        returned.status(303);
        assert_eq!(returned.location(), "/admin/");
        f.get(&cb, &session).await.status(401);
        assert_eq!(
            f.get("/admin/api/me", &session).await.json()["nickname"],
            "新昵称"
        );
    }
    f.post(
        "/admin/api/account-link",
        &session,
        json!({"section":"delete"}),
    )
    .await
    .status(422);
    for path in ["/admin/api/account", "/admin/api/password"] {
        f.call(
            if path.ends_with("account") {
                "PUT"
            } else {
                "POST"
            },
            path,
            &session,
            &[("content-type", "application/json")],
            "{}",
        )
        .await
        .status(404);
    }
}

fn notice(id: &str, kind: &str, data: Value) -> Value {
    json!({"id":id,"type":kind,"user_id":SUB.parse::<i64>().unwrap(),"at":"2026-12-31T10:10:10Z","data":data})
}
impl Fixture {
    async fn push(&self, body: &str, time: i64, signing: &str) -> Reply {
        let timestamp = time.to_string();
        let msg = format!("{timestamp}.{signing}");
        let mac = ring::hmac::sign(
            &ring::hmac::Key::new(ring::hmac::HMAC_SHA256, self.id.events.as_bytes()),
            msg.as_bytes(),
        );
        self.call(
            "POST",
            "/admin/oidc/events",
            "",
            &[
                ("content-type", "application/json"),
                ("x-dn7-time", &timestamp),
                ("x-dn7-signature", &crate::store::hex(mac.as_ref())),
            ],
            body,
        )
        .await
    }
    async fn notify(&self, msg: &Value) {
        let raw = serde_json::to_string_pretty(msg).unwrap();
        let res = self.push(&raw, now(), &raw).await;
        assert!(res.0.is_success(), "{}", res.0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn authenticated_events_are_durable_idempotent_and_scoped() {
    let f = Fixture::new().await;
    let first = f.login().await;
    let msg = notice(
        "06c3160a-bd5a-4fd4-a778-02cf31c01710",
        "groups.changed",
        json!({}),
    );
    let raw = serde_json::to_string_pretty(&msg).unwrap();
    f.push(&raw, now() - 1000, &raw).await.status(401);
    f.push(&raw, now(), &msg.to_string()).await.status(401);
    for _ in 0..2 {
        f.notify(&msg).await;
    }
    f.get("/admin/api/me", &first).await.status(200);
    f.id.override_access(json!({"is_system_admin":false,"groups":[]}));
    f.get("/admin/api/me", &first).await.status(403);
    f.id.override_access(json!({}));
    f.notify(&notice(
        "3143a363-84d0-4ae2-91a7-be802715745f",
        "access.changed",
        json!({}),
    ))
    .await;
    assert_eq!(
        f.site
            .read(|db| Ok(
                db.query_row("SELECT count(*) FROM dn7_inbox", [], |r| r.get::<_, i64>(0))?
            ))
            .unwrap(),
        2
    );
    f.get("/admin/api/me", &first).await.status(200);
    *f.id.sid.lock().unwrap() = GROUP.into();
    let second = f.login().await;
    f.notify(&notice(
        "d1524e43-7d88-4930-b3a2-1fb468e371e8",
        "session.revoked",
        json!({"sid":SID}),
    ))
    .await;
    f.get("/admin/api/me", &first).await.status(401);
    f.get("/admin/api/me", &second).await.status(200);
    assert_eq!(f.id.activity.load(Ordering::SeqCst), 0);
}
#[tokio::test(flavor = "multi_thread")]
async fn an_open_console_is_notified_without_extending_the_login() {
    let f = Fixture::new().await;
    let session = f.login().await;
    let listen = f.get("/admin/api/changes", &session);
    let update = async {
        while super::provider(&f.site).unwrap().changes.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
        f.notify(&notice(
            "77c96634-f76f-424b-b7fb-6e37e8ede277",
            "groups.changed",
            json!({}),
        ))
        .await;
    };
    let (changed, _) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
        tokio::join!(listen, update)
    })
    .await
    .unwrap();
    changed.status(200);
    assert_eq!(changed.json()["changed"], true);
    assert_eq!(f.id.activity.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn missed_profile_notification_is_pulled_retried_then_acknowledged() {
    let f = Fixture::new().await;
    let session = f.login().await;
    let event_id = "cc8dddc3-e4a2-4462-8fa9-97d6ed182e64";
    f.id.waiting
        .lock()
        .unwrap()
        .push(notice(event_id, "profile.updated", json!({})));
    *f.id.nickname.lock().unwrap() = "New name".into();
    super::events::catch_up(&f.site).await.unwrap();
    f.id.down.store(true, Ordering::SeqCst);
    super::events::drain(&f.site).await.unwrap();
    assert!(f.id.receipts.lock().unwrap().is_empty());
    f.site
        .db(|db| {
            assert_eq!(
                db.execute(
                    "UPDATE dn7_inbox SET next_try=0 WHERE done IS NULL AND attempts=1",
                    []
                )?,
                1
            );
            Ok(())
        })
        .unwrap();
    f.id.down.store(false, Ordering::SeqCst);
    super::events::drain(&f.site).await.unwrap();
    assert_eq!(f.id.receipts.lock().unwrap()[0]["event_id"], event_id);
    assert_eq!(
        f.get("/admin/api/me", &session).await.json()["nickname"],
        "New name"
    );
    assert_eq!(f.id.activity.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_account_loses_profile_and_session_and_retains_audit() {
    let f = Fixture::new().await;
    let cookie = f.login().await;
    f.post(
        "/admin/api/projects",
        &cookie,
        json!({"slug":"stay","name":"Kept"}),
    )
    .await
    .status(201);
    let event_id = "eb836482-87e5-4d4b-ba99-234cf159a1cc";
    let n = notice(event_id, "account.removed", json!({}));
    f.notify(&n).await;
    f.notify(&n).await;
    f.get("/admin/api/me", &cookie).await.status(401);
    super::events::drain(&f.site).await.unwrap();
    let receipts = f.id.receipts.lock().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["event_id"], event_id);
    assert_eq!(receipts[0]["result"], "failed");
    f.site
        .read(|db| {
            assert_eq!(
                db.query_row(
                    "SELECT actor FROM events WHERE action='project_created'",
                    [],
                    |r| r.get::<_, String>(0)
                )?,
                format!("dn7_id:{SUB}")
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM dn7_users", [], |r| r.get::<_, i64>(0))?,
                0
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM projects", [], |r| r.get::<_, i64>(0))?,
                1
            );
            Ok(())
        })
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn multiple_system_admins_share_policy_but_keep_separate_roles_and_audits() {
    let f = Fixture::new().await;
    let first = f.login().await;
    let peer = f.login_with_code("peer").await;
    let path = "/admin/api/settings/access";
    for (cookie, sub) in [(&first, SUB), (&peer, PEER_SUB)] {
        let me = f.get("/admin/api/me", cookie).await;
        me.status(200);
        assert_eq!(me.json()["id"], sub);
        assert_eq!(me.json()["is_system_admin"], true);
        f.get(path, cookie).await.status(200);
    }

    f.set_groups(&first, &[GROUP]).await.status(200);
    assert_eq!(f.get(path, &peer).await.json()["groups"], json!([GROUP]));
    f.id.override_access(json!({"is_system_admin":false}));
    f.notify(&notice(
        "914188bc-f21a-452e-984c-2edb58ba1443",
        "groups.changed",
        json!({}),
    ))
    .await;
    let me = f.get("/admin/api/me", &first).await;
    me.status(200);
    assert_eq!(me.json()["is_system_admin"], false);
    f.get("/admin/api/projects", &first).await.status(200);
    f.get(path, &first).await.status(403);
    f.set_groups(&first, &[]).await.status(403);
    f.set_groups(&peer, &[]).await.status(200);
    f.get("/admin/api/projects", &first).await.status(403);
    f.get(path, &peer).await.status(200);

    // Restoring the system role needs no new login or notification.
    f.id.override_access(json!({}));
    f.get(path, &first).await.status(200);
    let actors = f
        .site
        .read(|db| {
            let mut stmt = db
                .prepare("SELECT actor FROM events WHERE action='access_changed' ORDER BY rowid")?;
            Ok(stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap();
    assert_eq!(
        actors,
        [format!("dn7_id:{SUB}"), format!("dn7_id:{PEER_SUB}")]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn id_operator_needs_explicit_group_access_and_cannot_delegate() {
    let f = Fixture::new().await;
    let operator = json!({"is_system_admin":false,"groups":[
        {"id":OPERATOR_GROUP,"name":"DN7-ID 管理员"}
    ]});
    f.id.override_access(operator);
    let browser = f.start().await;
    f.get(&f.callback("code=ok"), &browser).await.status(403);
    let admin = f.login_with_code("peer").await;
    f.set_groups(&admin, &[OPERATOR_GROUP]).await.status(200);
    let session = f.login().await;
    f.get("/admin/", &session).await.status(200);
    f.get("/admin/api/projects", &session).await.status(200);
    f.get("/admin/api/settings/access", &session)
        .await
        .status(403);
    f.set_groups(&session, &[GROUP]).await.status(403);
    // Same display name with a different UUID does not match.
    f.id.override_access(json!({"is_system_admin":false,"groups":[
        {"id":GROUP,"name":"DN7-ID 管理员"}
    ]}));
    f.get("/admin/", &session).await.status(403);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_decisions_require_v018_claims_even_with_authorized_groups() {
    let f = Fixture::new().await;
    let legacy = json!({"is_system_admin":null, "super_admin":true, "admin":true});
    f.id.override_access(legacy.clone());
    let browser = f.start().await;
    let rejected = f.get(&f.callback("code=ok"), &browser).await;
    rejected.status(503);
    assert!(rejected.cookie().is_empty());

    f.id.override_access(json!({}));
    let session = f.login().await;
    f.set_groups(&session, &[GROUP]).await.status(200);
    for invalid in [
        legacy,
        json!({"is_system_admin":null}),
        json!({"is_system_admin":"true"}),
        json!({"is_system_admin":1}),
        json!({"groups":null}),
        json!({"groups":[{"id":"malformed"}]}),
    ] {
        f.id.override_access(invalid);
        f.get("/admin/api/me", &session).await.status(503);
        f.set_groups(&session, &[]).await.status(503);
    }
    f.id.override_access(
        json!({"is_system_admin":false, "super_admin":true, "admin":true, "groups":[]}),
    );
    f.get("/admin/api/me", &session).await.status(403);
    f.id.override_access(json!({}));
    assert_eq!(
        f.get("/admin/api/settings/access", &session).await.json()["groups"],
        json!([GROUP])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_current_system_admins_may_delegate_access_by_exact_group_id() {
    let f = Fixture::new().await;
    let session = f.login().await;
    let path = "/admin/api/settings/access";
    assert_eq!(f.id.directories.load(Ordering::SeqCst), 0);
    let initial = f.get(path, &session).await;
    initial.status(200);
    assert_eq!(initial.json()["groups"], json!([]));
    assert_eq!(
        initial.json()["items"],
        json!([
            {"id":SYSTEM_GROUP,"name":"系统管理员"},
            {"id":OPERATOR_GROUP,"name":"DN7-ID 管理员"},
            {"id":SECOND_GROUP,"name":"发布组"},
            {"id":GROUP,"name":"Operators"}
        ])
    );
    f.id.override_access(json!({"is_system_admin":false}));
    f.get("/admin/api/projects", &session).await.status(403);
    f.set_groups(&session, &[GROUP]).await.status(403);
    f.id.override_access(json!({}));
    f.set_groups(&session, &[SID]).await.status(422);
    f.set_groups(&session, &[GROUP, GROUP]).await.status(422);
    f.set_groups(&session, &[SECOND_GROUP, GROUP])
        .await
        .status(200);
    assert_eq!(
        f.get(path, &session).await.json()["groups"],
        json!([SECOND_GROUP, GROUP])
    );
    // Losing the system role during lookup must block saving even with group access.
    f.id.demote_on_lookup.store(true, Ordering::SeqCst);
    f.set_groups(&session, &[GROUP]).await.status(403);
    f.id.override_access(
        json!({"is_system_admin":false,"groups":[{"id":SECOND_GROUP,"name":"重命名"}]}),
    );
    f.get("/admin/api/projects", &session).await.status(200);
    f.id.override_access(json!({"is_system_admin":false}));
    let allowed = f.get("/admin/api/me", &session).await;
    allowed.status(200);
    assert_eq!(allowed.json()["is_system_admin"], false);
    f.get(path, &session).await.status(403);
    f.set_groups(&session, &[]).await.status(403);
    f.id.override_access(json!({"is_system_admin":false,"groups":[{"id":SID,"name":"Operators"}]}));
    f.get("/admin/", &session).await.status(403);
    f.id.override_access(json!({"is_system_admin":false,"groups":[]}));
    f.get("/admin/api/projects", &session).await.status(403);
    f.id.override_access(json!({"is_system_admin":true,"groups":[]}));
    f.set_groups(&session, &[]).await.status(200);
    f.id.override_access(json!({"is_system_admin":false}));
    f.get("/admin/api/projects", &session).await.status(403);
    f.id.override_access(json!({"is_system_admin":null}));
    f.get("/admin/api/me", &session).await.status(503);
    f.id.override_access(json!({}));
    let events = f
        .site
        .read(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM events WHERE action='access_changed' AND actor=?",
                [format!("dn7_id:{SUB}")],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .unwrap();
    assert_eq!(events, 2);
}
#[tokio::test(flavor = "multi_thread")]
async fn debug_uses_real_sso_without_production_capabilities_and_revoke_is_local() {
    let f = Fixture::environment(true).await;
    let cookie = f.login().await;
    let me = f.get("/admin/api/me", &cookie).await;
    me.status(200);
    assert_eq!(me.json()["debug"], true);
    assert_eq!(me.json()["is_system_admin"], true);
    for path in [
        "/admin/api/settings/access",
        "/admin/api/changes",
        "/admin/oidc/logout/callback",
    ] {
        f.get(path, &cookie).await.status(404);
    }
    for path in [
        "/admin/api/account-link",
        "/admin/oidc/events",
        "/admin/oidc/backchannel",
    ] {
        f.post(path, &cookie, json!({})).await.status(404);
    }
    f.site
        .db(|db| {
            db.execute(
                "INSERT INTO admin_access_groups(group_id) VALUES(?)",
                [GROUP],
            )?;
            Ok(())
        })
        .unwrap();
    f.id.override_access(json!({"is_system_admin":false}));
    f.get("/admin/", &cookie).await.status(403);
    let browser = f.start().await;
    f.get(&f.callback("code=ok"), &browser).await.status(403);
    f.id.override_access(json!({}));
    f.site
        .db(|db| {
            db.execute("UPDATE dn7_sessions SET token_expires=0", [])?;
            Ok(())
        })
        .unwrap();
    f.get("/admin/api/me", &cookie).await.status(200);
    let other = f.login().await;
    let exit = f.post("/admin/api/logout", &cookie, json!({})).await;
    exit.status(200);
    assert_eq!(exit.json()["url"], "/");
    assert_eq!(f.id.revocations.load(Ordering::SeqCst), 1);
    assert!(f.id.logout.lock().unwrap().is_empty());
    f.get("/admin/api/me", &cookie).await.status(401);
    f.get("/admin/api/me", &other).await.status(200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn debug_https_honors_the_registered_authority_with_http1_and_http2() {
    use axum::http::Version;
    let f = Fixture::environment(true).await;
    let cookie = f.login().await;
    let registered = "localhost:8443";
    let public = "dist.dn7.cn";
    for (authority, host, expected) in [
        (None, Some(registered), 200),
        (Some(registered), None, 200),
        (Some(registered), Some(registered), 200),
        (Some(public), None, 403),
        (None, Some(public), 403),
        (Some(registered), Some(public), 403),
        (Some(public), Some(registered), 403),
        (None, None, 403),
    ] {
        let mut req = Request::builder()
            .header(header::COOKIE, &cookie)
            .header("x-dn7-admin", "1")
            .extension(ConnectInfo(
                "127.0.0.1:63100".parse::<std::net::SocketAddr>().unwrap(),
            ));
        if let Some(name) = host {
            req = req.header(header::HOST, name);
        }
        let path = "/admin/api/me";
        req = match authority {
            Some(name) => req
                .version(Version::HTTP_2)
                .uri(format!("https://{name}{path}")),
            None => req.uri(path),
        };
        let res = crate::app::router(f.site.clone())
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), expected, "{authority:?} {host:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persisted_group_selection_wakes_open_consoles_and_allows_a_new_sign_in() {
    let f = Fixture::new().await;
    let cookie = f.login().await;
    let set = async {
        while super::provider(&f.site).unwrap().changes.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
        f.call(
            "PUT",
            "/admin/api/settings/access",
            &cookie,
            &[("content-type", "application/json"), ("origin", ORIGIN)],
            &json!({"groups":[GROUP]}).to_string(),
        )
        .await
        .status(200);
    };
    let (reply, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(f.get("/admin/api/changes", &cookie), set)
    })
    .await
    .unwrap();
    assert_eq!(reply.json()["changed"], true);
    let f = f.reopen();
    let lookups = f.id.directories.load(Ordering::SeqCst);
    f.id.override_access(json!({"is_system_admin":false}));
    let delegated = f.login().await;
    f.get("/admin/", &delegated).await.status(200);
    f.get("/admin/api/settings/access", &delegated)
        .await
        .status(403);
    // DN7 ID omits expired memberships on the very next introspection.
    f.id.override_access(json!({"is_system_admin":false,"groups":[]}));
    f.get("/admin/api/projects", &delegated).await.status(403);
    f.id.override_access(json!({"is_system_admin":false}));
    f.get("/admin/api/projects", &delegated).await.status(200);
    assert_eq!(f.id.directories.load(Ordering::SeqCst), lookups);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_and_debug_cannot_exchange_data_directories_before_the_first_login() {
    for debug in [true, false] {
        let f = Fixture::environment(debug).await;
        let root = f.dir.path();
        let (prefix, origin, policy, expected) = if debug {
            ("dn7_", ORIGIN, "event_secret_file='events'", "debug")
        } else {
            (
                "dn7_dev_",
                "https://localhost:8443",
                "environment='debug'",
                "production",
            )
        };
        fs::write(
            root.join("client"),
            format!("{prefix}{}", &token().unwrap()[..32]),
        )
        .unwrap();
        fs::write(
            root.join("site.toml"),
            format!(
                "[server]\nlisten='127.0.0.1:0'\npublic_origin='{origin}'\n\
                [dn7_id]\nclient_id_file='client'\nclient_secret_file='secret'\n{policy}\n"
            ),
        )
        .unwrap();
        let f = f.reopen();
        assert!(f.site.provider.is_none());
        f.get("/admin/", "").await.status(503);
        f.get("/", "").await.status(200);
        f.get("/healthz", "").await.status(200);
        assert_eq!(f.id.count(), 0);
        let bound = f
            .site
            .read(|db| {
                Ok(db.query_row(
                    "SELECT environment FROM auth_policy WHERE client_digest IS NULL",
                    [],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .unwrap();
        assert_eq!(bound, expected);
    }
}
