use crate::{
    download::{self, FileInfo},
    filters::{Artifact, Files, Pointer, Selection},
    store::*,
};
use axum::{
    Extension,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method},
    response::{Html, IntoResponse, Response},
};
use hashlink::LruCache;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::{
    collections::BTreeMap,
    fmt::Write,
    sync::{Arc, Mutex},
};

pub fn encode(name: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'.')
        .remove(b'-')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(name, SET).to_string()
}
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
#[derive(Default)]
struct Row {
    name: String,
    title: String,
    stamp: i64,
    bytes: Option<u64>,
    digest: String,
    latest: Option<String>,
    pointers: Vec<String>,
    platforms: std::collections::BTreeSet<String>,
    count: usize,
    total: u64,
}
enum Page {
    Dir(Bytes),
    File(FileInfo),
}

#[derive(Default)]
struct Project {
    versions: Vec<Row>,
    removed: std::collections::HashSet<String>,
    pointers: BTreeMap<String, Pointer>,
    releases: BTreeMap<String, Release>,
}
struct Release {
    stamp: i64,
    files: Files,
}
const MAX_PAGES: usize = 64;
const MAX_PAGE_BYTES: usize = 128 * 1024;

// The directory and file index can outlive a settings-only snapshot.
struct CatalogData {
    keys: Bytes,
    purge: Vec<(String, Option<i64>)>,
    index: Vec<Row>,
    projects: BTreeMap<String, Project>,
}

pub struct Catalog {
    data: Arc<CatalogData>,
    config: Settings,
    pub(crate) api_limits: crate::api_limits::ApiLimits,
    pages: Mutex<LruCache<String, Bytes>>,
}

impl CatalogData {
    fn load(db: &rusqlite::Connection) -> Result<Self> {
        let mut catalog = Self {
            keys: serde_json::json!({"format":1,"keys":[crate::signing::public_key(db)?]})
                .to_string()
                .into(),
            purge: Vec::new(),
            index: Vec::new(),
            projects: BTreeMap::new(),
        };
        let mut q =
            db.prepare("SELECT slug,name,updated FROM projects WHERE enabled=1 ORDER BY slug")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let name: String = r.get(0)?;
            catalog.projects.insert(name.clone(), Project::default());
            catalog.index.push(Row {
                name,
                title: r.get(1)?,
                stamp: r.get(2)?,
                ..Row::default()
            });
        }
        let mut q = db.prepare(
            "SELECT r.project,r.version,r.id,r.updated,f.path,f.id,f.bytes,f.sha256,r.channel,f.os,f.arch,f.signature
             FROM releases r JOIN projects p ON p.slug=r.project JOIN files f ON f.release=r.id
             WHERE p.enabled=1 AND r.status='published' AND f.ready=1
             ORDER BY r.updated DESC,r.version DESC,f.path",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let slug: String = r.get(0)?;
            let project = catalog.projects.get_mut(&slug).ok_or(INTERNAL)?;
            let version: String = r.get(1)?;
            let stamp = r.get(3)?;
            let channel: String = r.get(8)?;
            let base = format!("/{slug}/{}", encode(&version));
            let release = project.releases.entry(version).or_insert_with_key(|name| {
                project.versions.push(Row {
                    name: name.clone(),
                    title: channel,
                    stamp,
                    ..Row::default()
                });
                Release {
                    stamp,
                    files: Files::default(),
                }
            });
            let path: String = r.get(4)?;
            let name = path.rsplit('/').next().ok_or(INTERNAL)?.to_owned();
            let item = Artifact::new(
                &base,
                &path,
                FileInfo {
                    release: r.get::<_, String>(2)?.into(),
                    id: r.get(5)?,
                    len: r.get::<_, i64>(6)? as u64,
                    digest: r.get(7)?,
                    name,
                },
                r.get(9)?,
                r.get(10)?,
                r.get::<_, Vec<u8>>(11)?.try_into().map_err(|_| INTERNAL)?,
            );
            release.files.insert(path, item);
        }
        let mut pointers = db.prepare(
            "SELECT project,name,target,locked IS NOT NULL FROM pointers WHERE target IS NOT NULL",
        )?;
        let mut cursor = pointers.query([])?;
        while let Some(row) = cursor.next()? {
            if let Some(project) = catalog.projects.get_mut(&row.get::<_, String>(0)?) {
                project
                    .pointers
                    .insert(row.get(1)?, Pointer::new(row.get(2)?, row.get(3)?));
            }
        }
        for project in catalog.projects.values_mut() {
            // Reverse the directory order to match the SQL tie-breaker (updated, version).
            let options = crate::versions::ranked(
                project
                    .versions
                    .iter()
                    .rev()
                    .map(|row| (row.name.clone(), row.title.clone())),
            );
            for v in options {
                let files = &project.releases.get(&v.version).ok_or(INTERNAL)?.files;
                for (name, pointer) in &mut project.pointers {
                    if crate::versions::eligible(name, &v) {
                        pointer.consider(&v.version, files);
                    }
                }
            }
        }
        // Derive the public labels from the same immutable snapshot as /latest.json.
        for root in &mut catalog.index {
            let project = catalog.projects.get_mut(&root.name).ok_or(INTERNAL)?;
            root.latest = project.pointers.get("latest").map(|p| p.target.clone());
            for v in &mut project.versions {
                for (name, p) in &project.pointers {
                    if p.target == v.name {
                        v.pointers.push(name.clone());
                    }
                }
                let files = &project.releases.get(&v.name).ok_or(INTERNAL)?.files.by_path;
                v.count = files.len();
                for entry in files.values() {
                    v.total = v.total.saturating_add(entry.info.len);
                    if let Some(os) = entry.platform().0 {
                        root.platforms.insert(platform_label(os).to_owned());
                    }
                }
            }
        }
        let mut deleted =
            db.prepare("SELECT project,version,id,purge FROM releases WHERE status='removed'")?;
        let mut cursor = deleted.query([])?;
        while let Some(r) = cursor.next()? {
            if let Some(p) = catalog.projects.get_mut(&r.get::<_, String>(0)?) {
                p.removed.insert(r.get(1)?);
            }
            if r.get::<_, bool>(3)? {
                catalog.purge.push((r.get(2)?, None));
            }
        }
        let mut pending = db.prepare(
            "SELECT id,subject FROM events WHERE action='project_purge'
             AND NOT EXISTS (SELECT 1 FROM releases WHERE id=events.subject)",
        )?;
        let mut cursor = pending.query([])?;
        while let Some(r) = cursor.next()? {
            catalog.purge.push((r.get(1)?, Some(r.get(0)?)));
        }
        Ok(catalog)
    }
}

impl Catalog {
    fn new(config: Settings, data: Arc<CatalogData>, previous: Option<&Self>) -> Self {
        Self {
            api_limits: crate::api_limits::ApiLimits::new(&config, previous.map(|p| &p.api_limits)),
            data,
            config,
            pages: Mutex::new(LruCache::new(MAX_PAGES)),
        }
    }

    pub fn load(db: &rusqlite::Connection, previous: Option<&Self>) -> Result<Self> {
        Ok(Self::new(
            settings(db)?,
            Arc::new(CatalogData::load(db)?),
            previous,
        ))
    }

    pub fn with_settings(&self, db: &rusqlite::Connection) -> Result<Self> {
        Ok(Self::new(settings(db)?, Arc::clone(&self.data), Some(self)))
    }

    pub fn purge(&self) -> &[(String, Option<i64>)] {
        &self.data.purge
    }

    fn directory(&self, key: &str, segments: &[String], rows: &[Row]) -> Result<Bytes> {
        self.cached(key, || render(&self.config, segments, rows))
    }

    // Cache only the guide, root and known project listings. Never hold the LRU lock
    // while escaping text, rendering HTML or sending a response.
    fn cached(&self, key: &str, render_page: impl FnOnce() -> String) -> Result<Bytes> {
        if let Some(hit) = self.pages.lock().map_err(|_| INTERNAL)?.get(key).cloned() {
            return Ok(hit);
        }
        let body = Bytes::from(render_page());
        if body.len() <= MAX_PAGE_BYTES {
            self.pages
                .lock()
                .map_err(|_| INTERNAL)?
                .insert(key.to_owned(), body.clone());
        }
        Ok(body)
    }

    fn query(
        &self,
        ip: std::net::IpAddr,
        serve: impl FnOnce() -> Result<Response>,
    ) -> Result<Response> {
        if !self.api_limits.allow(ip)? {
            return Ok(([(axum::http::header::RETRY_AFTER, "1")], BUSY).into_response());
        }
        serve()
    }

    fn lookup(&self, segments: &[String], is_dir: bool) -> Result<Page> {
        if segments.is_empty() {
            return self
                .directory("", segments, &self.data.index)
                .map(Page::Dir);
        }
        let project = self.data.projects.get(&segments[0]).ok_or(MISSING)?;
        if segments.len() == 1 {
            return if is_dir {
                self.directory(&segments[0], segments, &project.versions)
                    .map(Page::Dir)
            } else {
                Err(MISSING)
            };
        }
        if project.removed.contains(&segments[1]) {
            return Err(Error(axum::http::StatusCode::GONE, "release removed"));
        }
        let release = project.releases.get(&segments[1]).ok_or(MISSING)?;
        let mut prefix = segments[2..].join("/");
        if !is_dir {
            return release
                .files
                .by_path
                .get(&prefix)
                .map(|file| file.info.clone())
                .map(Page::File)
                .ok_or(MISSING);
        }
        if !prefix.is_empty() {
            prefix.push('/');
        }
        let mut children = BTreeMap::new();
        for (path, entry) in release.files.by_path.range(prefix.clone()..) {
            let file = &entry.info;
            let Some(rest) = path.strip_prefix(&prefix) else {
                break;
            };
            let (name, bytes, digest) = match rest.split_once('/') {
                Some((folder, _)) => (folder, None, String::new()),
                None => (rest, Some(file.len), file.digest.clone()),
            };
            let child = children.entry(name).or_insert_with(|| Row {
                name: name.into(),
                stamp: release.stamp,
                bytes,
                digest,
                ..Row::default()
            });
            let (os, arch) = entry.platform();
            if let Some(os) = os {
                child.platforms.insert(platform_label(os).into());
            }
            if bytes.is_some() {
                child.title = arch.unwrap_or_default().into();
            }
            child.count += 1;
            child.total = child.total.saturating_add(file.len);
        }
        if children.is_empty() {
            return Err(MISSING);
        }
        let rows: Vec<_> = children.into_values().collect();
        Ok(Page::Dir(render(&self.config, segments, &rows).into()))
    }
}

fn platform_label(os: &str) -> &str {
    match os {
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        "android" => "Android",
        "ios" => "iOS",
        "freebsd" => "FreeBSD",
        "openbsd" => "OpenBSD",
        "netbsd" => "NetBSD",
        "dragonfly" => "DragonFly BSD",
        "solaris" => "Solaris",
        "aix" => "AIX",
        "haiku" => "Haiku",
        _ => os,
    }
}
fn badges(row: &Row, with_arch: bool) -> String {
    let mut out = String::new();
    for name in &row.platforms {
        let _ = write!(out, r#"<bdi>{}</bdi>"#, esc(name));
    }
    if with_arch && !row.title.is_empty() {
        let _ = write!(out, r#"<bdi>{}</bdi>"#, esc(&row.title));
    }
    if out.is_empty() {
        out.push('—');
    }
    out
}
fn render(c: &Settings, segments: &[String], rows: &[Row]) -> String {
    let icons = crate::assets::ICONS;
    let mut trail = String::new();
    let mut path = String::from("/");
    for name in segments {
        path.push_str(&encode(name));
        path.push('/');
        let _ = write!(trail, "<a href=\"{path}\">{}</a><span>/</span>", esc(name));
    }
    if segments.is_empty() {
        trail.push_str(r#"<span data-i18n="downloads">Downloads</span>"#);
    }
    let mut body = String::new();
    if !segments.is_empty() {
        let _ = write!(
            body,
            r#"<a href="../" class="back"><svg aria-hidden="true"><use href="{icons}#up"/></svg> ../ <span data-i18n="parent">Parent directory</span></a>"#
        );
    }
    if rows.is_empty() {
        let (key, label) = if segments.is_empty() {
            ("empty", "No projects published yet")
        } else {
            ("emptyFolder", "No files yet")
        };
        let _ = write!(
            body,
            r#"<div class="empty"><svg aria-hidden="true"><use href="{icons}#folder"/></svg><p data-i18n="{key}">{label}</p></div>"#
        );
    } else {
        // Each row has two icons. Inline their definitions only when this saves bytes.
        let symbols = if segments.len() <= 1 {
            include_str!(concat!(env!("OUT_DIR"), "/folders.html"))
        } else {
            include_str!(concat!(env!("OUT_DIR"), "/files.html"))
        };
        let icons = if rows.len().saturating_mul(2 * icons.len()) > symbols.len() {
            body.push_str(symbols);
            ""
        } else {
            icons
        };
        body.push_str("<ul id=\"items\">");
        for r in rows {
            let name = esc(&r.name);
            let end = if r.bytes.is_some() { "" } else { "/" };
            let link = format!("{path}{}{end}", encode(&r.name));
            let _ = write!(
                body,
                r#"<li data-size="{}" data-time="{}">"#,
                r.bytes.unwrap_or(r.total),
                r.stamp
            );
            let time = format!(r#"<time data-time="{0}">{0}</time>"#, r.stamp);
            let size = format!(
                r#"<span class="size" data-bytes="{0}">{0} B</span>"#,
                r.bytes.unwrap_or(r.total)
            );
            if r.bytes.is_none() {
                let _ = write!(
                    body,
                    r#"<a class="directory" href="{link}"><svg aria-hidden="true"><use href="{icons}#folder"/></svg><span><bdi dir="ltr">{name}/</bdi>"#
                );
                if segments.is_empty() && !r.title.is_empty() {
                    let _ = write!(body, "<small>{}</small>", esc(&r.title));
                }
                body.push_str("</span>");
                for pointer in &r.pointers {
                    let _ = write!(body, r#"<bdi class="pointer {0}">{0}</bdi>"#, esc(pointer));
                }
                let _ = write!(
                    body,
                    r#"<svg class="go" aria-hidden="true"><use href="{icons}#next"/></svg></a>"#
                );
            }
            match segments.len() {
                0 => {
                    if let Some(v) = &r.latest {
                        let _ = write!(
                            body,
                            r#"<a class="latest-version" href="{link}latest/"><bdi>{}</bdi></a>"#,
                            esc(v)
                        );
                    } else {
                        body.push_str("<span>—</span>");
                    }
                    let _ = write!(
                        body,
                        r#"<span class="platform">{}</span>{time}"#,
                        badges(r, false)
                    );
                }
                1 => {
                    let channel = esc(&r.title);
                    let _ = write!(
                        body,
                        r#"<span><span class="channel {channel}" data-i18n="{channel}">{channel}</span></span><span class="quantity">{}</span>{size}{time}"#,
                        r.count
                    );
                }
                _ if r.bytes.is_none() => {
                    let _ = write!(
                        body,
                        r#"<span class="platform">{}</span>{size}{time}"#,
                        badges(r, false)
                    );
                }
                _ => {
                    let icon = match r
                        .name
                        .rsplit_once('.')
                        .map_or("", |(_, ext)| ext)
                        .to_ascii_lowercase()
                        .as_str()
                    {
                        "zip" | "gz" | "xz" | "tar" | "7z" | "dmg" | "pkg" | "deb" | "rpm" => {
                            "package"
                        }
                        "exe" | "bin" | "sh" | "msi" | "" => "binary",
                        _ => "file",
                    };
                    let _ = write!(
                        body,
                        r#"<a class="file" href="{link}" download><svg aria-hidden="true"><use href="{icons}#{icon}"/></svg><bdi dir="ltr">{name}</bdi></a>
                        <span class="platform">{}</span>{size}
                        <a class="download" href="{link}" download aria-label="Download {name}"><svg aria-hidden="true"><use href="{icons}#download"/></svg><span data-i18n="download">Download</span></a>
                        <div class="digest" dir="ltr"><strong>SHA-256</strong><code>{}</code><button hidden type="button" class="copy" aria-label="Copy SHA-256"></button></div>"#,
                        badges(r, true),
                        esc(&r.digest)
                    );
                }
            }
            body.push_str("</li>");
        }
        body.push_str("</ul>")
    }
    let (kind, columns) = match segments.len() {
        0 => (
            "projects",
            r#"<span data-i18n="latest">Latest version</span><span data-i18n="platform">Platform</span><span data-i18n="time">Updated</span>"#,
        ),
        1 => (
            "versions",
            r#"<span data-i18n="type">Type</span><span data-i18n="files">Files</span><span data-i18n="size">Size</span><span data-i18n="time">Updated</span>"#,
        ),
        _ => (
            "files",
            r#"<span data-i18n="platform">Platform</span><span data-i18n="size">Size</span><span data-i18n="download">Download</span>"#,
        ),
    };
    branded(
        c,
        crate::assets::DIRECTORY,
        body.len(),
        |out, name| match name {
            "crumbs" => out.push_str(&trail),
            "listing" => out.push_str(&body),
            "count" => out.push_str(&rows.len().to_string()),
            "kind" => out.push_str(kind),
            "columns" => out.push_str(columns),
            "countKey" => out.push_str(if segments.len() >= 2 {
                "items"
            } else {
                "folders"
            }),
            _ => unreachable!(),
        },
    )
}

pub async fn docs(State(s): State<Site>) -> Result<Html<Bytes>> {
    let current = s.catalog.load();
    let snapshot = current.as_ref().ok_or(INTERNAL)?;
    // Slugs never contain a slash. A project named "docs" still owns /docs/.
    let guide = snapshot.cached("/docs", || {
        let project = snapshot.data.index.iter().find(|p| p.latest.is_some());
        branded(
            &snapshot.config,
            crate::assets::DOCS,
            0,
            |out, name| match name {
                "example" => out.push_str(&esc(project.map_or("dn7-distribution", |p| &p.name))),
                _ => unreachable!(),
            },
        )
    })?;
    Ok(Html(guide))
}

fn branded(
    c: &Settings,
    template: &str,
    extra: usize,
    mut render: impl FnMut(&mut String, &str),
) -> String {
    let logo = if c.logo.is_empty() {
        crate::assets::LOGO
    } else {
        &c.logo
    };
    let mut out = String::with_capacity(template.len() + extra);
    for part in template.split("{{") {
        if let Some((name, tail)) = part.split_once("}}") {
            match name {
                "title" => out.push_str(&esc(&c.title)),
                "footer" => out.push_str(&esc(&c.footer)),
                "logo" => out.push_str(&esc(logo)),
                "product" => {
                    if c.title == "DN7" {
                        out.push_str("<span>/</span><b>Distribution</b>");
                    }
                }
                _ => render(&mut out, name),
            }
            out.push_str(tail);
        } else {
            out.push_str(part)
        }
    }
    out
}

pub async fn browse(
    State(s): State<Site>,
    Extension(ip): Extension<crate::proxy::IpStatus>,
    Extension(disconnect): Extension<crate::app::Disconnect>,
    uri: axum::http::Uri,
    method: Method,
    h: HeaderMap,
) -> Result<Response> {
    if method != Method::GET && method != Method::HEAD {
        return Err(MISSING);
    }
    let path = uri.path();
    if !path.starts_with('/') {
        return Err(MISSING);
    }
    let is_dir = path.ends_with('/');
    let mut parts = vec![];
    if path != "/" {
        for raw in path[1..].strip_suffix('/').unwrap_or(&path[1..]).split('/') {
            let name = percent_decode_str(raw).decode_utf8().map_err(|_| MISSING)?;
            if matches!(name.as_ref(), "" | "." | "..") || name.contains(['/', '\\']) {
                return Err(MISSING);
            }
            parts.push(name.into_owned());
        }
    }
    let (config, info) = {
        let current = s.catalog.load();
        let snapshot = current.as_ref().ok_or(INTERNAL)?;
        if !is_dir {
            match parts.as_slice() {
                [root, file] if root == ".well-known" && file == "dn7-distribution.json" => {
                    return snapshot.query(ip.client_ip, || {
                        Ok((
                            [(axum::http::header::CONTENT_TYPE, "application/json")],
                            snapshot.data.keys.clone(),
                        )
                            .into_response())
                    });
                }
                [slug, file] if matches!(file.as_str(), "latest.json" | "preview.json") => {
                    return snapshot.query(ip.client_ip, || {
                        let project = snapshot.data.projects.get(slug).ok_or(MISSING)?;
                        let selection = Selection::parse(&uri)?;
                        let name = file.strip_suffix(".json").ok_or(MISSING)?;
                        let version = project
                            .pointers
                            .get(name)
                            .ok_or(MISSING)?
                            .select(&selection)?;
                        let release = project.releases.get(version).ok_or(MISSING)?;
                        release.files.respond(version, &selection)
                    });
                }
                [slug, version, file]
                    if file == "manifest.json"
                        && !matches!(version.as_str(), "latest" | "preview") =>
                {
                    return snapshot.query(ip.client_ip, || {
                        let project = snapshot.data.projects.get(slug).ok_or(MISSING)?;
                        if project.removed.contains(version) {
                            return Err(Error(axum::http::StatusCode::GONE, "release removed"));
                        }
                        let release = project.releases.get(version).ok_or(MISSING)?;
                        release.files.respond(version, &Selection::parse(&uri)?)
                    });
                }
                _ => {}
            }
        }
        if let [slug, name, ..] = parts.as_slice()
            && let Some(suffix) = path.splitn(4, '/').nth(3)
            && let Some(pointer) = snapshot
                .data
                .projects
                .get(slug)
                .and_then(|p| p.pointers.get(name))
        {
            // Segments have been validated. Keep path escaping, directory slash and query intact.
            let mut location = format!("/{}/{}/{}", slug, encode(&pointer.target), suffix);
            if let Some(query) = uri.query() {
                location.push('?');
                location.push_str(query);
            }
            return Ok((
                axum::http::StatusCode::FOUND,
                [(axum::http::header::LOCATION, location)],
            )
                .into_response());
        }
        match snapshot.lookup(&parts, is_dir)? {
            Page::Dir(body) => return Ok(Html(body).into_response()),
            Page::File(info) => (snapshot.config.clone(), info),
        }
    };
    download::send(
        s,
        ip.client_ip,
        config,
        info,
        h,
        method == Method::HEAD,
        disconnect,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_listings_share_row_icons_without_repeating_the_hash() {
        let settings = Settings::default();
        let rows = (0..100)
            .map(|i| Row {
                name: format!("v1.0.{i}"),
                title: "stable".into(),
                ..Row::default()
            })
            .collect::<Vec<_>>();
        let project = ["demo".to_owned()];
        let html = render(&settings, &project, &rows);
        assert!(html.matches(crate::assets::ICONS).count() < 12);
        for id in ["folder", "next"] {
            assert_eq!(html.matches(&format!("<symbol id=\"{id}\"")).count(), 1);
            assert_eq!(html.matches(&format!("href=\"#{id}\"")).count(), 100);
        }
        let short = render(&settings, &project, &rows[..1]);
        assert!(!short.contains("<symbol"));
        assert!(short.contains(&format!("{}#folder", crate::assets::ICONS)));

        let files = (0..60)
            .map(|i| Row {
                name: format!("asset{i}.{}", ["zip", "bin", "txt"][i % 3]),
                bytes: Some(15),
                ..Row::default()
            })
            .collect::<Vec<_>>();
        let html = render(&settings, &["demo".into(), "v1.0.0".into()], &files);
        for id in ["package", "binary", "file", "download"] {
            assert_eq!(html.matches(&format!("<symbol id=\"{id}\"")).count(), 1);
            assert!(html.contains(&format!("href=\"#{id}\"")));
        }
    }

    #[test]
    fn settings_reuse_the_index_but_not_stale_pages() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        let db = store.conn.lock().unwrap();
        let old = Catalog::load(&db, None).unwrap();
        let before = old.directory("", &[], &[]).unwrap();
        let hit = old.directory("", &[], &[]).unwrap();
        assert_eq!(before.as_ptr(), hit.as_ptr());
        db.execute("UPDATE site SET settings=?", [r#"{"title":"Revised"}"#])
            .unwrap();
        let next = old.with_settings(&db).unwrap();
        assert!(Arc::ptr_eq(&old.data, &next.data));
        assert_ne!(before, next.directory("", &[], &[]).unwrap());
        assert!(!Arc::ptr_eq(
            &old.data,
            &Catalog::load(&db, Some(&next)).unwrap().data
        ));
    }

    #[test]
    fn directory_cache_limits_pages_and_body_size() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        let db = store.conn.lock().unwrap();
        let snapshot = Catalog::load(&db, None).unwrap();
        for i in 0..=MAX_PAGES {
            let key = format!("p{i}");
            snapshot
                .directory(&key, std::slice::from_ref(&key), &[])
                .unwrap();
        }
        let huge = Row {
            title: "d".repeat(MAX_PAGE_BYTES),
            ..Row::default()
        };
        snapshot.directory("", &[], &[huge]).unwrap();
        let pages = snapshot.pages.lock().unwrap();
        assert_eq!(pages.len(), MAX_PAGES);
        assert!(pages.peek("p0").is_none());
        assert!(pages.peek("").is_none());
    }
}
