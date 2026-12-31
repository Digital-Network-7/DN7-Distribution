//! Wire checks share the production acceptor, sender timeout and graceful shutdown.
use super::*;
use std::{
    net::{SocketAddr, TcpListener},
    process::Command,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::oneshot,
    time::{Instant, sleep, timeout},
};

pub(super) struct Server {
    pub(super) origin: String,
    address: SocketAddr,
    client: reqwest::Client,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Server {
    pub(super) async fn start(s: &Console, tls: bool) -> Self {
        let root = s.f.dir.path();
        let mut client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(85))
            .redirect(reqwest::redirect::Policy::none());
        let config = if tls {
            let certificate = root.join("cert.pem");
            let key = root.join("key.pem");
            fs::write(root.join("tls.cnf"),"[req]\nprompt=no\ndistinguished_name=dn\nx509_extensions=ext\n[dn]\nCN=localhost\n[ext]\nsubjectAltName=IP:127.0.0.1,DNS:localhost\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n").unwrap();
            let output = Command::new("openssl")
                .current_dir(root)
                .env("RANDFILE", root.join("random"))
                .args([
                    "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-config",
                    "tls.cnf", "-keyout", "key.pem", "-out", "cert.pem",
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "test certificate generation failed"
            );
            let trusted = reqwest::Certificate::from_pem(&fs::read(&certificate).unwrap()).unwrap();
            client = client.add_root_certificate(trusted);
            let mut cfg = crate::config::load(&root.join("site.toml")).unwrap().server;
            cfg.tls_cert = Some(certificate);
            cfg.tls_key = Some(key);
            crate::app::tls(&cfg).await.unwrap()
        } else {
            None
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let scheme = if tls { "https" } else { "http" };
        let origin = format!("{scheme}://{address}");
        let (stop, rx) = oneshot::channel();
        let task = tokio::spawn(crate::app::run_server(
            s.f.site.clone(),
            listener,
            config,
            false,
            async move {
                let _ = rx.await;
            },
        ));
        let server = Self {
            origin,
            address,
            stop,
            task,
            client: client.build().unwrap(),
        };
        assert_eq!(
            server
                .get("/healthz")
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "ok\n"
        );
        server
    }

    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(format!("{}{path}", self.origin))
    }
    pub(super) async fn stop(self) {
        self.stop.send(()).unwrap();
        timeout(Duration::from_secs(8), self.task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
    async fn partial(&self, path: &str, key: &str, bytes: usize, first: &[u8]) -> TcpStream {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        stream.write_all(format!("PUT {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {key}\r\nContent-Length: {bytes}\r\nConnection: close\r\n\r\n",self.address).as_bytes()).await.unwrap();
        stream.write_all(first).await.unwrap();
        stream
    }
}

impl Console {
    async fn uploads(&self, n: usize) {
        timeout(Duration::from_secs(6), async {
            while self.data().join("uploads").read_dir().unwrap().count() != n {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("upload count did not converge");
    }
    async fn transfer_settings(&self, all: usize, per_ip: usize, rate: usize) {
        self.admin(
            "PATCH",
            "/settings",
            json!({"card":"limits","max_connections":all,"per_ip":per_ip,
            "mbps":0,"ip_mbps":0,"connection_mbps":rate}),
            200,
        )
        .await;
    }
}

async fn idle(tls: bool) {
    let s = Console::new().await;
    let server = Server::start(&s, tls).await;
    s.transfer_settings(0, 1, 0).await;
    s.trust_loopback().await;
    s.publish("1", &vec![b'x'; 16 * 1024 * 1024]).await;
    let path = "/xxx/1/file";
    let idle = server
        .get(path)
        .header("x-real-ip", "2001:db8:1:2::1")
        .send()
        .await
        .unwrap();
    assert_eq!(idle.status(), 200);
    let probe = |ip: &str| {
        server
            .get(path)
            .header("x-real-ip", ip)
            .header("range", "bytes=0-0")
            .send()
    };
    let same = "2001:db8:1:2::2";
    let different = "2001:db8:1:3::1";
    s.transfer_settings(1, 1, 0).await;
    assert_eq!(probe(different).await.unwrap().status(), 429);
    s.transfer_settings(0, 1, 0).await;
    assert_eq!(probe(same).await.unwrap().status(), 429);
    let other = probe(different).await.unwrap();
    assert_eq!(other.status(), 206);
    assert_eq!(other.bytes().await.unwrap(), "x");
    sleep(Duration::from_secs(55)).await;
    assert_eq!(probe(same).await.unwrap().status(), 429);
    timeout(Duration::from_secs(15), async {
        loop {
            let r = probe(same).await.unwrap();
            if r.status() == 206 {
                assert_eq!(r.bytes().await.unwrap(), "x");
                break;
            }
            assert_eq!(r.status(), 429);
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("idle transfer did not release its slot");
    assert!(idle.bytes().await.is_err());
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_http_and_https_downloads_release_their_slots_after_one_minute() {
    tokio::join!(idle(false), idle(true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uploads_require_a_valid_key_before_taking_key_and_site_slots() {
    let s = Console::new().await;
    let server = Server::start(&s, false).await;
    let mut connections = Vec::new();
    let mut owner = String::new();
    let mut path = String::new();
    for i in 0..4 {
        owner = if i == 0 {
            s.key.clone()
        } else {
            string(&s.issue("xxx", &[]).await["key"]).to_owned()
        };
        let batch = s
            .as_key(
                &owner,
                "POST",
                "/releases",
                manifest(&format!("upload{i}"), &[("file", b"abc")]),
                201,
            )
            .await;
        path = upload_path(&batch, 0);
        for _ in 0..4 {
            connections.push(server.partial(&path, &owner, 3, b"a").await);
        }
        s.uploads(connections.len()).await;
        s.upload(&owner, &path, b"abc", 429).await;
    }
    let extra = s.issue("xxx", &[]).await;
    let extra = string(&extra["key"]);
    let batch = s
        .as_key(
            extra,
            "POST",
            "/releases",
            manifest("extra", &[("file", b"abc")]),
            201,
        )
        .await;
    s.upload(extra, &upload_path(&batch, 0), b"abc", 429).await;
    s.upload("invalid", &path, b"abc", 401).await;
    s.upload(&s.key, &path, b"abc", 403).await;
    drop(connections);
    s.uploads(0).await;
    s.upload(&owner, &path, b"abc", 200).await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_upload_cleanup_and_discard_during_transfer_are_retryable() {
    let s = Console::new().await;
    let server = Server::start(&s, false).await;
    let data = b"abcdefgh".repeat(131072);
    let files = &[("dir/app", &data[..])];
    let batch = s.api("POST", "/releases", manifest("v3", files), 201).await;
    let url = upload_path(&batch, 0);
    let partial = server.partial(&url, &s.key, data.len(), &data[..128]).await;
    s.uploads(1).await;
    drop(partial);
    s.uploads(0).await;
    let publish = format!("/releases/{}/publish", string(&batch["id"]));
    s.api("POST", &publish, json!({}), 409).await;
    s.upload(&s.key, &url, &data, 200).await;
    s.api("POST", &publish, json!({}), 200).await;
    let batch = s
        .api("POST", "/releases", manifest("partial", files), 201)
        .await;
    let mut stream = server
        .partial(&upload_path(&batch, 0), &s.key, data.len(), &data[..128])
        .await;
    s.uploads(1).await;
    crate::ops::cleanup(&s.data()).unwrap();
    s.uploads(1).await;
    s.api(
        "POST",
        &format!("/releases/{}/discard", string(&batch["id"])),
        json!({}),
        200,
    )
    .await;
    stream.write_all(&data[128..]).await.unwrap();
    let mut response = String::new();
    timeout(Duration::from_secs(6), stream.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    assert!(response.starts_with("HTTP/1.1 404"));
    s.uploads(0).await;

    let path = "/xxx/v3/dir/app";
    s.transfer_settings(0, 1, 1).await;
    let before = s.read("/overview").await["traffic"].as_u64().unwrap();
    let start = Instant::now();
    let mut response = server.get(path).send().await.unwrap();
    let mut body = Vec::new();
    while body.len() < 65536 {
        body.extend_from_slice(&response.chunk().await.unwrap().unwrap());
    }
    assert_eq!(body, data[..body.len()]);
    assert!(start.elapsed() > Duration::from_millis(160));
    assert_eq!(server.get(path).send().await.unwrap().status(), 429);
    drop(response);
    server.stop().await;
    let stats = s.read("/overview").await;
    assert!((65536..data.len() as u64).contains(&(stats["traffic"].as_u64().unwrap() - before)));
    assert_eq!(stats["downloads"], 0);
}
