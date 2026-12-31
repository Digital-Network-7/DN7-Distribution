//! Login through the first-party SDK, using only the local loopback issuer.
use super::*;

const START: &str = "/admin/oidc/browser/start";
const LOGOUT: &str = "/admin/api/logout?mode=embed";
const ENDED: &str = "/admin/oidc/logout/complete";

async fn exit_ticket(f: &Fixture, cookie: &str) -> Value {
    let r = f.post(LOGOUT, cookie, json!({})).await;
    r.status(200);
    let v = r.json();
    assert_eq!(v["action"], "logout");
    assert_eq!(v["origin"], ORIGIN);
    assert_eq!(v.as_object().unwrap().len(), 4);
    assert!(!r.2.contains("access-first"));
    let key = v["request"].as_str().unwrap();
    assert_eq!(
        v["frame"],
        format!("{}/embed/logout?request={key}", f.id.issuer)
    );
    json!({"request":key,"receipt":"r".repeat(43)})
}

#[tokio::test(flavor = "multi_thread")]
async fn embedded_logout_only_ends_the_device_that_confirmed_once() {
    let f = Fixture::new().await;
    f.post(LOGOUT, "", json!({})).await.status(401);
    let first = f.login().await;
    let cancelled = exit_ticket(&f, &first).await;
    f.get("/admin/api/me", &first).await.status(200);
    let data = exit_ticket(&f, &first).await;
    assert_ne!(cancelled["request"], data["request"]);
    *f.id.sid.lock().unwrap() = GROUP.into();
    let second = f.login().await;
    f.post(ENDED, &second, data.clone()).await.status(401);
    f.post(ENDED, "", data.clone()).await.status(401);
    for origin in [None, Some("https://other.dn7.cn")] {
        let mut headers = vec![("content-type", "application/json")];
        if let Some(origin) = origin {
            headers.push(("origin", origin));
        }
        f.call("POST", ENDED, &first, &headers, &data.to_string())
            .await
            .status(403);
    }
    assert_eq!(f.id.redemptions.load(Ordering::SeqCst), 0);
    let done = f.post(ENDED, &first, data.clone()).await;
    done.status(204);
    assert!(
        done.1[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    f.post(ENDED, &first, data).await.status(401);
    assert_eq!(f.id.redemptions.load(Ordering::SeqCst), 1);
    f.get("/admin/api/me", &first).await.status(401);
    f.get("/admin/api/me", &second).await.status(200);
}

#[tokio::test(flavor = "multi_thread")]
async fn embedded_logout_accepts_a_bound_receipt_even_after_backchannel() {
    let f = Fixture::new().await;
    let session = f.login().await;
    let data = exit_ticket(&f, &session).await;
    f.backchannel(&f.id.jwt("logout+jwt", logout_claims(&f.id)))
        .await
        .status(200);
    f.id.override_access(json!({"active":false}));
    f.post(ENDED, &session, data).await.status(204);
    f.get("/admin/api/me", &session).await.status(401);
    let count: i64 = f
        .site
        .read(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM events WHERE action='logout'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn embedded_logout_validates_ticket_purpose_outcome_and_expiry() {
    let f = Fixture::new().await;
    let session = f.login().await;
    for patch in [
        json!({"frame":"https://other.dn7.cn/embed/logout"}),
        json!({"action":"login"}),
        json!({"origin":"https://other.dn7.cn"}),
    ] {
        *f.id.browser_ticket.lock().unwrap() = patch;
        f.post(LOGOUT, &session, json!({})).await.status(503);
    }
    *f.id.browser_ticket.lock().unwrap() = json!({});
    for patch in [json!({"action":"login"}), json!({"ended":false})] {
        *f.id.browser_reply.lock().unwrap() = patch;
        let data = exit_ticket(&f, &session).await;
        f.post(ENDED, &session, data.clone()).await.status(401);
        f.post(ENDED, &session, data).await.status(401);
        f.get("/admin/api/me", &session).await.status(200);
    }
    *f.id.browser_reply.lock().unwrap() = json!({});
    let data = exit_ticket(&f, &session).await;
    f.site
        .db(|db| {
            db.execute("UPDATE dn7_flows SET expires=0", [])?;
            Ok(())
        })
        .unwrap();
    f.post(ENDED, &session, data).await.status(401);
    f.get("/admin/api/me", &session).await.status(200);
    f.id.override_access(json!({"active":false}));
    f.post(LOGOUT, &session, json!({})).await.status(401);
}

#[tokio::test(flavor = "multi_thread")]
async fn spent_receipts_expire_and_top_level_fallback_invalidates_pending_login() {
    let f = Fixture::new().await;
    let guest = f.get("/admin/", "").await.cookie();
    let mut spent = ticket(&f, &guest).await;
    spent["receipt"] = json!("s".repeat(43));
    f.post(FINISH, &guest, spent.clone()).await.status(401);
    f.post(FINISH, &guest, spent).await.status(401);
    assert_eq!(f.id.redemptions.load(Ordering::SeqCst), 1);
    let next = ticket(&f, &guest).await;
    f.get("/admin/oidc/login", &guest).await.status(303);
    f.post(FINISH, &guest, next).await.status(401);
    assert_eq!(f.id.redemptions.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn non_first_party_origins_use_only_top_level_login() {
    let f = Fixture::with_origin(false, "https://dist.example").await;
    f.post(START, "", init()).await.status(403);
    let page = f.get("/admin/", "").await;
    page.status(303);
    assert_eq!(
        page.location(),
        format!("{}/authorize?request=opaque-login", f.id.issuer)
    );
    assert!(!page.2.contains("dn7-id.js"));
    assert!(f.id.count() > 0);
}
const FINISH: &str = "/admin/oidc/browser/complete";
fn init() -> Value {
    json!({"action":"login","screen_hint":"login","silent":true,"dn7_watch":false})
}
async fn ticket(f: &Fixture, cookie: &str) -> Value {
    let r = f.post(START, cookie, init()).await;
    r.status(200);
    let data = r.json();
    assert_eq!(data.as_object().unwrap().len(), 4);
    assert_eq!(data["action"], "login");
    assert_eq!(data["origin"], ORIGIN);
    let key = data["request"].as_str().unwrap();
    assert_eq!(key.len(), 43);
    assert_eq!(
        data["frame"],
        format!("{}/embed/login?request={key}", f.id.issuer)
    );
    for hidden in ["nonce", "state", "code_challenge"] {
        assert!(!r.2.contains(&f.id.field(hidden)));
    }
    json!({"request":key,"receipt":"r".repeat(43)})
}

#[tokio::test(flavor = "multi_thread")]
async fn only_guest_admin_pages_load_the_sdk_and_debug_still_redirects() {
    let f = Fixture::new().await;
    for path in ["/admin", "/admin/"] {
        let r = f.get(path, "").await;
        r.status(200);
        assert!(!r.cookie().is_empty());
        assert_eq!(r.1[header::CACHE_CONTROL], "no-store");
        assert!(
            r.2.contains("https://id.dn7.cn/dn7-id.js") && r.2.contains("/assets/signin.js?v=")
        );
        assert!(r.2.contains("/admin/oidc/login"));
        assert!(
            !r.2.contains("data-tab=")
                && !r.2.contains("/assets/admin.js")
                && !r.2.contains("password")
        );
        let csp = r.1[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        for allowed in [
            "frame-src https://id.dn7.cn",
            "connect-src 'self' https://id.dn7.cn",
            "script-src 'self' https://id.dn7.cn",
            "frame-ancestors 'none'",
        ] {
            assert!(csp.contains(allowed));
        }
        assert!(!csp.contains("unsafe-inline"));
        f.get("/admin/api/me", &r.cookie()).await.status(401);
    }
    for path in ["/", "/healthz", "/assets/signin.js"] {
        let r = f.get(path, "").await;
        r.status(200);
        assert!(
            !r.1[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("id.dn7.cn")
        );
    }
    assert_eq!(f.id.count(), 0);
    let session = f.login().await;
    let page = f.get("/admin/", &session).await;
    page.status(200);
    assert!(!page.2.contains("dn7-id.js"));
    let csp = page.1[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(csp.contains("frame-src https://id.dn7.cn/embed/logout"));
    assert!(csp.contains("script-src 'self';") && csp.contains("connect-src 'self';"));
    assert_eq!(csp.matches("id.dn7.cn").count(), 1);
    let debug = Fixture::environment(true).await;
    for path in ["/admin", "/admin/"] {
        let r = debug.get(path, "").await;
        r.status(303);
        assert!(
            r.location()
                .starts_with(&format!("{}/authorize?", debug.id.issuer))
        );
    }
    for path in [START, FINISH] {
        debug.post(path, "", init()).await.status(404);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sdk_receipt_uses_pkce_live_groups_and_one_host_only_session() {
    let f = Fixture::new().await;
    let guest = f.get("/admin/", "").await.cookie();
    let body = ticket(&f, &guest).await;
    let r = f.post(FINISH, &guest, body.clone()).await;
    r.status(204);
    assert!(r.2.is_empty());
    assert!(r.cookie().starts_with("__Secure-dn7_dist="));
    let cookie = &r.1[header::SET_COOKIE].to_str().unwrap();
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("Secure") && !cookie.contains("Domain=")
    );
    f.get("/admin/api/me", &r.cookie()).await.status(200);
    assert_eq!(f.id.activity.load(Ordering::SeqCst), 0);
    f.post(FINISH, &guest, body).await.status(401);
    assert_eq!(f.id.redemptions.load(Ordering::SeqCst), 1);
    f.id.override_access(json!({"is_system_admin":false,"groups":[]}));
    f.get("/admin/", &r.cookie()).await.status(403);
    let other = f.get("/admin/", "").await.cookie();
    let denied = f.post(FINISH, &other, ticket(&f, &other).await).await;
    denied.status(403);
    assert_eq!(denied.json()["error"], "access_denied");
    assert!(denied.cookie().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn sdk_requires_bound_guest_origin_and_single_use_state() {
    let f = Fixture::new().await;
    let guest = f.get("/admin/", "").await.cookie();
    let other = f.get("/admin/", "").await.cookie();
    f.post(START, "", init()).await.status(401);
    for change in [
        json!({"action":"logout"}),
        json!({"screen_hint":"signup"}),
        json!({"dn7_watch":true}),
        json!({"return_to":"/"}),
    ] {
        let mut v = init();
        v.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        f.post(START, &guest, v).await.status(400);
    }
    for origin in [None, Some("https://other.dn7.cn")] {
        let mut headers = vec![("content-type", "application/json")];
        if let Some(o) = origin {
            headers.push(("origin", o));
        }
        f.call("POST", START, &guest, &headers, &init().to_string())
            .await
            .status(403);
    }
    assert_eq!(f.id.count(), 0);
    let body = ticket(&f, &guest).await;
    f.post(FINISH, &other, body.clone()).await.status(401);
    f.call(
        "POST",
        FINISH,
        &guest,
        &[
            ("origin", "https://other.dn7.cn"),
            ("content-type", "application/json"),
        ],
        &body.to_string(),
    )
    .await
    .status(403);
    f.post(
        FINISH,
        &guest,
        json!({"request":body["request"],"receipt":"short"}),
    )
    .await
    .status(400);
    assert_eq!(f.id.redemptions.load(Ordering::SeqCst), 0);
    let (a, b) = tokio::join!(
        f.post(FINISH, &guest, body.clone()),
        f.post(FINISH, &guest, body)
    );
    let mut codes = [a.0.as_u16(), b.0.as_u16()];
    codes.sort();
    assert_eq!(codes, [204, 401]);
    assert_eq!(f.id.redemptions.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn sdk_cannot_replace_a_signed_in_tab_or_admit_expired_tickets() {
    let f = Fixture::new().await;
    let guest = f.get("/admin/", "").await.cookie();
    let another = f.get("/admin/", &guest).await;
    assert!(another.cookie().is_empty() || another.cookie() == guest);
    let a = ticket(&f, &guest).await;
    let b = ticket(&f, &guest).await;
    let r = f.post(FINISH, &guest, b).await;
    r.status(204);
    let current = format!("{}; {}", guest, r.cookie());
    for (path, msg) in [(START, init()), (FINISH, a.clone())] {
        let rejected = f.post(path, &current, msg).await;
        assert_eq!(rejected.0.as_u16(), 409);
        assert!(rejected.cookie().is_empty());
    }
    f.post(FINISH, &guest, a).await.status(401);
    let other = f.get("/admin/", "").await.cookie();
    let old = ticket(&f, &other).await;
    f.site
        .db(|db| {
            db.execute("UPDATE dn7_flows SET expires=0", [])?;
            Ok(())
        })
        .unwrap();
    f.post(FINISH, &other, old).await.status(401);
    f.get("/admin/api/me", &r.cookie()).await.status(200);
}

#[tokio::test(flavor = "multi_thread")]
async fn sdk_rejects_mismatched_descriptors_and_results_without_issuing_cookies() {
    let f = Fixture::new().await;
    let guest = f.get("/admin/", "").await.cookie();
    for patch in [
        json!({"action":"logout"}),
        json!({"request":"bad"}),
        json!({"origin":"https://other.dn7.cn"}),
        json!({"frame":"https://id.dn7.cn/other"}),
    ] {
        *f.id.browser_ticket.lock().unwrap() = patch;
        f.post(START, &guest, init()).await.status(503);
    }
    *f.id.browser_ticket.lock().unwrap() = json!({});
    for patch in [
        json!({"action":"logout"}),
        json!({"iss":"https://other.dn7.cn"}),
        json!({"state":"stale"}),
        json!({"code":""}),
    ] {
        *f.id.browser_reply.lock().unwrap() = patch;
        let result = f.post(FINISH, &guest, ticket(&f, &guest).await).await;
        result.status(401);
        assert!(result.cookie().is_empty());
    }
    *f.id.browser_reply.lock().unwrap() = json!({});
    *f.id.grant.lock().unwrap() = json!({"nonce":"incorrect"});
    f.post(FINISH, &guest, ticket(&f, &guest).await)
        .await
        .status(401);
    f.id.down.store(true, Ordering::SeqCst);
    f.post(START, &guest, init()).await.status(503);
    assert_eq!(
        f.site
            .read(|db| Ok(
                db.query_row("SELECT COUNT(*) FROM dn7_sessions", [], |row| row
                    .get::<_, i64>(0))?
            ))
            .unwrap(),
        0
    );
}
