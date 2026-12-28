//! The check and serve commands use the same read-only configuration loader.
use serde::Deserialize;
use std::{
    fs::File,
    io::Read,
    io::Write,
    net::IpAddr,
    net::SocketAddr,
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub server: Server,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Server {
    pub listen: SocketAddr,
    #[serde(default = "data")]
    pub data_dir: PathBuf,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub trusted_proxy: Option<IpAddr>,
    pub public_origin: Option<String>,
}

/// Direct launches always use the same site, even from a different working directory.
pub fn local_path() -> std::io::Result<PathBuf> {
    let bin = std::env::current_exe()?;
    create_default(&bin.with_file_name("config.toml"))
}

fn create_default(path: &Path) -> std::io::Result<PathBuf> {
    if !path.try_exists()? {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        tmp.write_all(include_bytes!("../config.example.toml"))?;
        tmp.as_file().sync_all()?;
        // Never overwrite a configuration installed during a concurrent first launch.
        match tmp.persist_noclobber(path) {
            Ok(_) => eprintln!("Created {}", path.display()),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.error),
        }
    }
    Ok(path.to_owned())
}

#[cfg(test)]
#[test]
fn local_config_is_created_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let server = load(&create_default(&path).unwrap()).unwrap().server;
    assert_eq!(server.listen.to_string(), "127.0.0.1:8080");
    assert_eq!(server.data_dir, dir.path().join("data"));
    std::fs::write(&path, "invalid").unwrap();
    assert!(load(&create_default(&path).unwrap()).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "invalid");
}

fn data() -> PathBuf {
    "data".into()
}
pub(crate) fn load(path: &Path) -> Result<Config, String> {
    let file = File::open(path).map_err(|err| format!("cannot open file ({err})"))?;
    if !file.metadata().is_ok_and(|info| info.is_file()) {
        return Err("expected a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("cannot read file ({err})"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("file exceeds 64 KiB".into());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "expected UTF-8")?;
    let mut c: Config = toml::from_str(text).map_err(|error| {
        // Parser diagnostics can include the original line and its contents.
        let line = error.span().map_or(1, |span| {
            bytes[..span.start.min(bytes.len())]
                .iter()
                .filter(|&&b| b == b'\n')
                .count()
                + 1
        });
        format!("invalid [server] configuration near line {line}")
    })?;
    let server = &mut c.server;
    if server.data_dir.as_os_str().is_empty()
        || server.tls_cert.is_some() != server.tls_key.is_some()
    {
        return Err("provide data_dir and both TLS paths or neither".into());
    }
    if let Some(origin) = server.public_origin.as_deref() {
        let uri = origin
            .parse::<axum::http::Uri>()
            .map_err(|_| "invalid public_origin")?;
        if uri.scheme_str() != Some("https")
            || uri.authority().is_none()
            || uri.query().is_some()
            || uri.path() != "/"
            || origin.ends_with('/')
            || origin.contains('@')
        {
            return Err("public_origin must be an HTTPS origin without a path".into());
        }
    }
    if server.trusted_proxy.is_some()
        && (server.public_origin.is_none() || server.tls_cert.is_some())
    {
        return Err("a trusted proxy requires public_origin and plain upstream HTTP".into());
    }
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    server.data_dir = base.join(&server.data_dir);
    for file in [&mut server.tls_cert, &mut server.tls_key]
        .into_iter()
        .flatten()
    {
        *file = base.join(&*file);
    }
    Ok(c)
}
