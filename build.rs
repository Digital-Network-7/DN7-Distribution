//! Fingerprint embedded resources and precompress them for offline deployments.
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::{env, fmt::Write as _, fs, io::Write as _, path::PathBuf};

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=web");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Icons must be finalized before the script that embeds their URLs.
    let mut urls = Vec::<(String, String)>::new();
    for src in [
        "public/dn7.svg",
        "public/directory.svg",
        "public/download.css",
        "public/download-i18n.js",
        "admin/charts.js",
        "admin/admin.css",
        "admin/admin.js",
        "public/index.html",
        "admin/index.html",
    ] {
        let (group, name) = src.split_once('/').unwrap();
        let mut body = fs::read_to_string(format!("web/{src}"))?;
        for (path, url) in &urls {
            body = body.replace(path, url);
        }
        if name == "index.html" {
            fs::write(out.join(format!("{group}.html")), body)?;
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
