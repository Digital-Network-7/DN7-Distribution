//! End-to-end contracts through the real router. Login always goes through the
//! local test issuer. The temporary site has its own database and signing key.
use super::*;
use axum::body::Bytes;
use std::path::PathBuf;

mod action;
mod delivery;
mod limits;
mod platforms;
mod publishing;
mod resilience;
mod signatures;
mod versions;
mod wire;

struct Console {
    f: Fixture,
    cookie: String,
    key: String,
    key_id: String,
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap()
}
fn manifest(version: &str, files: &[(&str, &[u8])]) -> Value {
    let files: Vec<_> = files
        .iter()
        .map(|(path, data)| json!({"path":path,"bytes":data.len(),"sha256":sha(data)}))
        .collect();
    json!({"version":version,"files":files})
}

fn upload_path(batch: &Value, index: usize) -> String {
    format!(
        "/api/v1/releases/{}/files/{}",
        string(&batch["id"]),
        string(&batch["files"][index]["id"])
    )
}

impl Console {
    async fn new() -> Self {
        let f = Fixture::new().await;
        let cookie = f.login().await;
        let mut s = Self {
            f,
            cookie,
            key: String::new(),
            key_id: String::new(),
        };
        s.project("xxx").await;
        let issued = s.issue("xxx", &[]).await;
        s.key = string(&issued["key"]).into();
        s.key_id = string(&issued["id"]).into();
        s
    }

    fn restart(self) -> Self {
        self.f.site.traffic.flush(&self.f.site).unwrap();
        Self {
            f: self.f.reopen(),
            ..self
        }
    }

    fn data(&self) -> PathBuf {
        self.f.dir.path().join("data")
    }

    fn sql(&self, statement: &str) {
        self.f
            .site
            .db(|db| Ok(db.execute_batch(statement)?))
            .unwrap();
    }

    fn count(&self, query: &str) -> i64 {
        self.f
            .site
            .read(|db| Ok(db.query_row(query, [], |r| r.get(0))?))
            .unwrap()
    }

    async fn project(&self, slug: &str) {
        self.admin(
            "POST",
            "/projects",
            json!({"slug":slug,"name":slug.to_uppercase()}),
            201,
        )
        .await;
    }

    async fn issue(&self, slug: &str, permissions: &[&str]) -> Value {
        let mut info = json!({"project":slug,"name":"CI"});
        if !permissions.is_empty() {
            info["permissions"] = json!(permissions);
        }
        self.admin("POST", "/keys", info, 201).await
    }

    async fn admin(&self, method: &str, path: &str, data: Value, status: u16) -> Value {
        let path = format!("/admin/api{path}");
        let r = self
            .f
            .call(
                method,
                &path,
                &self.cookie,
                &[
                    ("content-type", "application/json"),
                    ("origin", ORIGIN),
                    ("x-dn7-activity", "1"),
                ],
                &data.to_string(),
            )
            .await;
        parse(&r, &path, status)
    }

    async fn read(&self, path: &str) -> Value {
        self.admin("GET", path, Value::Null, 200).await
    }

    async fn authorized(&self, key: &str, method: &str, path: &str, data: Value) -> Reply {
        self.f
            .call(
                method,
                &format!("/api/v1{path}"),
                "",
                &[
                    ("content-type", "application/json"),
                    ("authorization", &format!("Bearer {key}")),
                ],
                &data.to_string(),
            )
            .await
    }

    async fn as_key(&self, key: &str, method: &str, path: &str, data: Value, status: u16) -> Value {
        let r = self.authorized(key, method, path, data).await;
        parse(&r, path, status)
    }

    async fn api(&self, method: &str, path: &str, data: Value, status: u16) -> Value {
        self.as_key(&self.key, method, path, data, status).await
    }

    async fn get(&self, path: &str, status: u16) -> Reply {
        let r = self.f.get(path, "").await;
        assert_eq!(r.0.as_u16(), status, "GET {path}");
        r
    }

    async fn bytes(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        status: u16,
    ) -> (HeaderMap, Bytes) {
        let (code, headers, body) = self.f.raw(method, path, "", headers, Body::empty()).await;
        assert_eq!(code.as_u16(), status, "{method} {path}");
        (headers, body)
    }

    async fn upload(&self, key: &str, path: &str, data: &[u8], status: u16) {
        let r = self
            .f
            .call_body(
                "PUT",
                path,
                "",
                &[
                    ("content-type", "application/octet-stream"),
                    ("authorization", &format!("Bearer {key}")),
                ],
                Body::from(data.to_vec()),
            )
            .await;
        r.status(status);
    }

    async fn stage(&self, key: &str, doc: Value, files: &[(&str, &[u8])]) -> String {
        let batch = self.as_key(key, "POST", "/releases", doc, 201).await;
        assert_eq!(files.len(), batch["files"].as_array().unwrap().len());
        for (i, file) in batch["files"].as_array().unwrap().iter().enumerate() {
            let (_, data) = files
                .iter()
                .find(|(name, _)| file["path"] == *name)
                .unwrap();
            self.upload(key, &upload_path(&batch, i), data, 200).await;
        }
        string(&batch["id"]).into()
    }

    async fn publish_as(
        &self,
        key: &str,
        version: &str,
        channel: Option<&str>,
        files: &[(&str, &[u8])],
    ) -> String {
        let mut doc = manifest(version, files);
        if let Some(channel) = channel {
            doc["channel"] = json!(channel);
        }
        let id = self.stage(key, doc, files).await;
        self.as_key(
            key,
            "POST",
            &format!("/releases/{id}/publish"),
            json!({}),
            200,
        )
        .await;
        id
    }

    async fn publish(&self, version: &str, data: &[u8]) -> String {
        self.publish_as(&self.key, version, None, &[("file", data)])
            .await
    }
}

fn parse(r: &Reply, path: &str, status: u16) -> Value {
    assert_eq!(r.0.as_u16(), status, "{path}");
    if r.1
        .get(header::CONTENT_TYPE)
        .is_some_and(|h| h.as_bytes().starts_with(b"application/json"))
        && !r.2.is_empty()
    {
        r.json()
    } else {
        Value::Null
    }
}
