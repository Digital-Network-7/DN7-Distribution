//! Fingerprint embedded resources and precompress them for offline deployments.
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::{env, fmt::Write as _, fs, io::Write as _, path::PathBuf};

// Generate local references for long listings from the same trusted SVG as short listings.
fn row_symbols(sprite: &str, names: &[&str]) -> String {
    let mut defs = String::from("<div hidden><svg>");
    for name in names {
        let tag = format!(r#"<symbol id="{name}""#);
        let (_, tail) = sprite.split_once(&tag).expect("missing row icon");
        let (body, _) = tail.split_once("</symbol>").expect("unclosed row icon");
        defs.push_str(&tag);
        defs.push_str(body);
        defs.push_str("</symbol>");
    }
    defs.push_str("</svg></div>");
    defs
}

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=web");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let header = fs::read_to_string("web/public/header.html")?;
    // Icons must be finalized before the script that embeds their URLs.
    let mut urls = Vec::<(String, String)>::new();
    for src in [
        "public/dn7.svg",
        "public/directory.svg",
        "public/download.css",
        "public/download-i18n.js",
        "public/docs.css",
        "public/docs.js",
        "public/docs.html",
        "admin/charts.js",
        "admin/admin.css",
        "admin/admin.js",
        "admin/signin.js",
        "admin/signin.html",
        "public/index.html",
        "admin/index.html",
    ] {
        let (group, name) = src.split_once('/').unwrap();
        let mut body = fs::read_to_string(format!("web/{src}"))?;
        if group == "public" && name.ends_with(".html") {
            let (href, label) = if name == "docs.html" {
                ("/", "Downloads")
            } else {
                ("/docs", "API Docs")
            };
            let nav = header
                .replace("{{switchHref}}", href)
                .replace("{{switchLabel}}", label);
            body = body.replace("{{header}}", &nav);
        }
        if name == "admin.js" {
            body = [
                fs::read_to_string("web/admin/identity.js")?,
                fs::read_to_string("web/admin/model.js")?,
                body,
            ]
            .join("\n");
        }
        for (path, url) in &urls {
            body = body.replace(path, url);
        }
        if name == "directory.svg" {
            fs::write(
                out.join("folders.html"),
                row_symbols(&body, &["folder", "next"]),
            )?;
            fs::write(
                out.join("files.html"),
                row_symbols(
                    &body,
                    &["folder", "next", "file", "binary", "package", "download"],
                ),
            )?;
        }
        if name.ends_with(".html") {
            let output = if name == "index.html" {
                format!("{group}.html")
            } else {
                name.into()
            };
            fs::write(out.join(output), body)?;
            continue;
        }
        let path = format!("/assets/{name}");
        let mut url = format!("{path}?v=");
        for byte in Sha256::digest(body.as_bytes()) {
            write!(url, "{byte:02x}").unwrap();
        }
        fs::write(out.join(format!("{name}.url")), &url)?;
        urls.push((path, url));
        fs::write(out.join(name), &body)?;
        let file = fs::File::create(out.join(format!("{name}.gz")))?;
        let mut gzip = GzEncoder::new(file, Compression::best());
        gzip.write_all(body.as_bytes())?;
        gzip.finish()?;
    }
    Ok(())
}
