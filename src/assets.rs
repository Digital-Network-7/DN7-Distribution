//! Only exact, content-addressed URLs may be kept across upgrades.
use crate::store::Site;
use axum::{
    Router,
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{MethodRouter, get},
};

pub const LOGO: &str = include_str!(concat!(env!("OUT_DIR"), "/dn7.svg.url"));
pub const ICONS: &str = include_str!(concat!(env!("OUT_DIR"), "/directory.svg.url"));
pub const DIRECTORY: &str = include_str!(concat!(env!("OUT_DIR"), "/public.html"));
pub const DOCS: &str = include_str!(concat!(env!("OUT_DIR"), "/docs.html"));

pub const ADMIN: &str = include_str!(concat!(env!("OUT_DIR"), "/admin.html"));
pub const SIGNIN: &str = include_str!(concat!(env!("OUT_DIR"), "/signin.html"));

pub fn routes() -> Router<Site> {
    macro_rules! asset {
        ($file:literal, $mime:expr) => {
            serve(
                $mime,
                include_str!(concat!(env!("OUT_DIR"), "/", $file, ".url")),
                include_bytes!(concat!(env!("OUT_DIR"), "/", $file)),
                include_bytes!(concat!(env!("OUT_DIR"), "/", $file, ".gz")),
            )
        };
    }
    const JS: &str = "text/javascript; charset=utf-8";
    const CSS: &str = "text/css; charset=utf-8";
    Router::new()
        .route("/assets/admin.js", asset!("admin.js", JS))
        .route("/assets/signin.js", asset!("signin.js", JS))
        .route("/assets/admin.css", asset!("admin.css", CSS))
        .route("/assets/charts.js", asset!("charts.js", JS))
        .route("/assets/download.css", asset!("download.css", CSS))
        .route("/assets/download-i18n.js", asset!("download-i18n.js", JS))
        .route("/assets/docs.js", asset!("docs.js", JS))
        .route("/assets/docs.css", asset!("docs.css", CSS))
        .route("/assets/dn7.svg", asset!("dn7.svg", "image/svg+xml"))
        .route(
            "/assets/directory.svg",
            asset!("directory.svg", "image/svg+xml"),
        )
}

fn serve(
    mime: &'static str,
    url: &'static str,
    plain: &'static [u8],
    gzip: &'static [u8],
) -> MethodRouter<Site> {
    get(move |uri: Uri, headers: HeaderMap| async move {
        let mut response: Response = match prefer_gzip(&headers) {
            Some(true) => ([(header::CONTENT_ENCODING, "gzip")], gzip).into_response(),
            Some(false) => plain.into_response(),
            None => {
                return (
                    StatusCode::NOT_ACCEPTABLE,
                    [(header::VARY, "Accept-Encoding")],
                )
                    .into_response();
            }
        };
        let h = response.headers_mut();
        h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
        if uri.path_and_query().is_some_and(|p| p.as_str() == url) {
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
        }
        response
    })
}

// An explicit gzip exclusion takes precedence over '*'. A client that sends no
// preferences gets identity. Never compress downloads, ranges or authenticated JSON.
fn prefer_gzip(headers: &HeaderMap) -> Option<bool> {
    let (mut gzip, mut identity, mut wildcard) = (None, None, None);
    for field in headers.get_all(header::ACCEPT_ENCODING) {
        for entry in field.to_str().unwrap_or_default().split(',') {
            let mut parts = entry.split(';');
            let name = parts.next()?.trim();
            let q = match parts.next() {
                None => 1.0,
                Some(param) => param
                    .split_once('=')
                    .filter(|(key, _)| key.trim().eq_ignore_ascii_case("q"))
                    .and_then(|(_, value)| value.trim().parse::<f32>().ok())
                    .filter(|value| (0.0..=1.0).contains(value))
                    .unwrap_or(0.0),
            };
            if name.eq_ignore_ascii_case("gzip") {
                gzip = Some(q);
            } else if name.eq_ignore_ascii_case("identity") {
                identity = Some(q);
            } else if name == "*" {
                wildcard = Some(q);
            }
        }
    }
    let gzip = gzip.or(wildcard).unwrap_or(0.0);
    if gzip > 0.0 && gzip >= identity.unwrap_or(0.0) {
        Some(true)
    } else if identity == Some(0.0) || (identity.is_none() && wildcard == Some(0.0)) {
        None
    } else {
        Some(false)
    }
}
