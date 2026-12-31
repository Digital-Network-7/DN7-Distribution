use super::*;

const KEYS: &str = "/.well-known/dn7-distribution.json";
const LATEST: &str = "/xxx/latest.json";
const PREVIEW: &str = "/xxx/preview.json";
const FIXED: &str = "/xxx/v1.0.0/manifest.json";

impl Console {
    async fn rates(&self, total: u64, rate: u64, burst: u64) {
        self.admin(
            "PATCH",
            "/settings",
            json!({"card":"api_limits","api_rps":total,"api_ip_rps":rate,"api_ip_burst":burst}),
            200,
        )
        .await;
    }
    async fn limited(&self, method: &str, path: &str, headers: &[(&str, &str)]) {
        let (h, data) = self.bytes(method, path, headers, 429).await;
        assert_eq!(h[header::RETRY_AFTER], "1");
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
        if method == "HEAD" {
            assert!(data.is_empty());
        }
    }
    pub(super) async fn trust_loopback(&self) {
        self.admin(
            "PUT",
            "/settings/proxy",
            json!({"enabled":true,"trusted_proxies":["127.0.0.1"],"real_ip_header":"X-Real-IP"}),
            200,
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rate_settings_round_trip_independently_of_transfer_settings() {
    let s = Console::new().await;
    let initial = s.read("/settings").await;
    for (k, v) in [
        ("api_rps", 0),
        ("api_ip_rps", 20),
        ("api_ip_burst", 50),
        ("max_connections", 0),
        ("mbps", 100),
        ("per_ip", 12),
        ("ip_mbps", 30),
        ("connection_mbps", 24),
    ] {
        assert_eq!(initial[k], v);
    }
    for (name, n) in [("max_connections", 10001), ("per_ip", 0)] {
        let mut doc = initial.clone();
        doc[name] = json!(n);
        s.admin("PUT", "/settings", doc, 422).await;
    }
    for (k, v) in [
        ("api_rps", json!(1000001)),
        ("api_ip_rps", json!(-1)),
        ("api_ip_burst", json!(0)),
        ("api_ip_burst", json!(1000001)),
        ("api_rps", json!(0.5)),
        ("per_ip", json!(2)),
    ] {
        let mut doc = json!({"card":"api_limits","api_rps":0,"api_ip_rps":20,"api_ip_burst":50});
        doc[k] = v;
        s.admin("PATCH", "/settings", doc, 422).await;
    }
    assert_eq!(s.read("/settings").await, initial);
    s.rates(9, 5, 3).await;
    let mut expected = initial;
    for (k, v) in [("api_rps", 9), ("api_ip_rps", 5), ("api_ip_burst", 3)] {
        expected[k] = json!(v);
    }
    assert_eq!(s.read("/settings").await, expected);
    s.admin("PATCH","/settings",json!({"card":"limits","max_connections":29,"mbps":50,"per_ip":4,"ip_mbps":18,"connection_mbps":9}),200).await;
    let mut saved = s.read("/settings").await;
    assert_eq!(saved["per_ip"], 4);
    assert_eq!(saved["max_connections"], 29);
    assert_eq!(saved["api_ip_burst"], 3);
    let s = s.restart();
    assert_eq!(s.read("/settings").await, saved);
    s.admin("PATCH","/settings",json!({"card":"limits","max_connections":0,"mbps":100,"per_ip":4,"ip_mbps":18,"connection_mbps":9}),200).await;
    saved["max_connections"] = json!(0);
    saved["mbps"] = json!(100);
    assert_eq!(s.restart().read("/settings").await, saved);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_public_metadata_uses_the_shared_budget() {
    let s = Console::new().await;
    s.publish_as(&s.key, "v1.0.0", None, &[("latest.json", b"asset")])
        .await;
    s.rates(0, 1, 4).await;
    s.bytes("HEAD", KEYS, &[], 200).await;
    s.get(&format!("{LATEST}?installed_sha256={}", sha("asset")), 204)
        .await;
    s.get("/xxx/preview%2Ejson?os=bad", 422).await;
    s.get("/absent/v1.0.0/manifest.json", 404).await;
    for path in [
        LATEST,
        PREVIEW,
        FIXED,
        KEYS,
        "/absent/latest.json",
        "/xxx/%6Catest.json",
    ] {
        s.limited("GET", path, &[]).await;
    }
    s.limited("HEAD", KEYS, &[]).await;
    s.limited("GET", PREVIEW, &[("x-real-ip", "192.0.2.8")])
        .await;
    s.get("/healthz", 200).await;
    s.get("/xxx/", 200).await;
    s.get("/xxx/latest/manifest.json", 302).await;
    assert_eq!(s.get("/xxx/v1.0.0/latest.json", 200).await.2, "asset");
    s.get("/api/v1/releases", 401).await;
    s.admin(
        "PUT",
        "/projects/xxx",
        json!({"name":"Updated","enabled":true}),
        200,
    )
    .await;
    s.limited("GET", KEYS, &[]).await;
    s.rates(0, 0, 1).await;
    for _ in 0..65 {
        s.get(KEYS, 200).await;
    }
    s.rates(0, 1, 1).await;
    s.get(FIXED, 200).await;
    s.limited("GET", LATEST, &[]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_limits_are_atomic_and_use_the_configured_client_ip() {
    let s = Arc::new(Console::new().await);
    s.rates(0, 1, 7).await;
    let mut queries = tokio::task::JoinSet::new();
    for _ in 0..24 {
        let s = s.clone();
        queries.spawn(async move { s.f.get(KEYS, "").await.0.as_u16() });
    }
    let mut ok = 0;
    while let Some(response) = queries.join_next().await {
        match response.unwrap() {
            200 => ok += 1,
            429 => (),
            other => panic!("unexpected response {other}"),
        }
    }
    assert_eq!(ok, 7);
    s.trust_loopback().await;
    s.rates(0, 1, 1).await;
    for (ip, status) in [
        ("2001:db8:1::1", 200),
        ("2001:db8:1::cafe", 429),
        ("2001:db8:1:1::1", 200),
        ("192.0.2.4", 200),
        ("::ffff:192.0.2.4", 429),
        ("192.0.2.5", 200),
    ] {
        s.bytes("GET", KEYS, &[("x-real-ip", ip)], status).await;
    }
    s.rates(1, 0, 1).await;
    s.bytes("GET", KEYS, &[("x-real-ip", "192.0.2.100")], 200)
        .await;
    s.limited("GET", KEYS, &[("x-real-ip", "192.0.2.101")])
        .await;
    s.rates(0, 0, 1).await;
    s.bytes("GET", KEYS, &[("x-real-ip", "192.0.2.101")], 200)
        .await;
}
