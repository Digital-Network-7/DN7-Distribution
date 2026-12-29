//! Standalone distribution site.
mod admin;
mod app;
mod auth;
mod config;
mod download;
mod filters;
mod ops;
mod platform;
mod proxy;
mod public;
mod quota;
mod releases;
mod signing;
mod store;
mod verify_platform;
mod versions;

use std::{
    env,
    io::{self, IsTerminal, Read},
    path::Path,
    process::ExitCode,
};
use store::{BAD, Result, Store};
use zeroize::Zeroizing;

const USAGE: &str = "Usage: dn7-distribution  (set up and run beside the executable)\n       dn7-distribution <check|serve|cleanup|migrate> --config <path>\n       dn7-distribution init --config <path> [--username <name>]\n       dn7-distribution verify --public-key <keyset.json> <mirror> <project> <version|latest|preview> [--platform <os|-> <arch|->] [--min-sequence <n>]\n       Use - for one unspecified platform dimension. --min-sequence requires latest or preview.";

fn read_password_hash() -> Result<String> {
    let interactive = io::stdin().is_terminal();
    let mut pw = Zeroizing::new(String::new());
    if interactive {
        *pw = rpassword::prompt_password("New admin password: ")?;
        let confirm = Zeroizing::new(rpassword::prompt_password("Repeat password: ")?);
        if *pw != *confirm {
            return Err(store::Error(BAD.0, "passwords do not match"));
        }
    } else {
        io::stdin().take(260).read_to_string(&mut pw)?;
        if pw.ends_with('\n') {
            pw.pop();
            if pw.ends_with('\r') {
                pw.pop();
            }
        }
    }
    auth::hash(&pw)
}

fn init(root: &Path, username: &str) -> Result<()> {
    auth::validate_username(username)?;
    let hash = read_password_hash()?;
    insert_admin(&Store::open(root)?, username, hash)
}

fn initialize_if_needed(store: &Store) -> Result<()> {
    let ready: bool = store.conn.lock().map_err(|_| store::INTERNAL)?.query_row(
        "SELECT EXISTS(SELECT 1 FROM admin)",
        [],
        |row| row.get(0),
    )?;
    if !ready {
        eprintln!("First launch: set a password for admin (12–256 bytes).");
        let hash = loop {
            match read_password_hash() {
                Err(e) if e.0 == BAD.0 && io::stdin().is_terminal() => eprintln!("{}", e.1),
                result => break result?,
            }
        };
        insert_admin(store, "admin", hash)?;
    }
    Ok(())
}

fn insert_admin(store: &Store, username: &str, hash: String) -> Result<()> {
    let db = store.conn.lock().map_err(|_| store::INTERNAL)?;
    if db.execute(
        "INSERT OR IGNORE INTO admin(id,password,username) VALUES(1,?,?)",
        rusqlite::params![hash, username],
    )? != 1
    {
        return Err(store::CONFLICT);
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    if let [mode, flag, key, mirror, project, version, rest @ ..] = args.as_slice()
        && mode == "verify"
        && flag == "--public-key"
    {
        let verify = || -> Result<()> {
            let p = project.to_str().ok_or(BAD)?;
            let v = version.to_str().ok_or(BAD)?;
            let (options, minimum) = match rest {
                [options @ .., opt, n] if opt == "--min-sequence" => (
                    options,
                    Some(
                        n.to_str()
                            .and_then(|s| s.parse::<i64>().ok())
                            .filter(|n| *n >= 0)
                            .ok_or(BAD)?,
                    ),
                ),
                _ => (rest, None),
            };
            let (dir, keys) = (Path::new(mirror), Path::new(key));
            match options {
                [] if minimum.is_none() || matches!(v, "latest" | "preview") => {
                    signing::verify_mirror(dir, keys, p, v, minimum.unwrap_or_default())
                }
                [opt, os, arch] if opt == "--platform" => verify_platform::verify_platform(
                    dir,
                    keys,
                    p,
                    v,
                    os.to_str().ok_or(BAD)?,
                    arch.to_str().ok_or(BAD)?,
                    minimum,
                ),
                _ => Err(BAD),
            }
        };
        if verify().is_ok() {
            println!("verify OK");
            return ExitCode::SUCCESS;
        }
        eprintln!("mirror verification failed");
        return ExitCode::FAILURE;
    }
    let local;
    let (mode, path, extra) = match args.as_slice() {
        [] => {
            local = match config::local_path() {
                Ok(path) => path,
                Err(e) => {
                    eprintln!(
                        "Cannot prepare config.toml beside the executable ({e}). Use a writable directory or specify serve --config <path>."
                    );
                    return ExitCode::from(78);
                }
            };
            ("start", local.as_path(), args.as_slice())
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!("dn7-distribution {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        [mode, flag, path, extra @ ..]
            if flag == "--config"
                && !path.is_empty()
                && ((mode == "init" && extra.len() == 2 && extra[0] == "--username")
                    || (extra.is_empty()
                        && matches!(
                            mode.to_str(),
                            Some("check" | "serve" | "init" | "cleanup" | "migrate")
                        ))) =>
        {
            (mode.to_str().unwrap(), Path::new(path), extra)
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let server = match config::load(path) {
        Ok(c) => c.server,
        Err(e) => {
            eprintln!("Configuration error: {e}");
            return ExitCode::from(78);
        }
    };
    let root = &server.data_dir;
    let result = match mode {
        "check" | "serve" | "start" => {
            let tls = match app::tls(&server).await {
                Ok(t) => t,
                Err(_) => {
                    eprintln!("Configuration error: invalid TLS certificate or private key");
                    return ExitCode::from(78);
                }
            };
            if mode == "check" {
                if proxy::Policy::load(&server).is_err() {
                    eprintln!("Configuration error: invalid trusted proxy settings");
                    return ExitCode::from(78);
                }
                println!("Configuration OK");
                return ExitCode::SUCCESS;
            }
            return match app::serve(server, tls, mode == "start").await {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("Service error: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        "init" => init(
            root,
            extra.get(1).map_or("admin", |v| v.to_str().unwrap_or("")),
        ),
        "cleanup" => ops::cleanup(root),
        "migrate" => Store::migrate(&server),
        _ => unreachable!(),
    };
    match result {
        Ok(()) => {
            println!("{mode} OK");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{mode}: {}", e.1);
            ExitCode::FAILURE
        }
    }
}
