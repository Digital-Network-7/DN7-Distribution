//! Standalone distribution site.
mod admin;
mod api_limits;
mod app;
mod assets;
mod auth;
mod config;
mod diagnostics;
mod download;
mod filters;
mod oidc;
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

use std::{env, path::Path, process::ExitCode};
use store::{BAD, Result, Store};

const USAGE: &str = "Usage: dn7-distribution  (set up and run beside the executable)\n       dn7-distribution <check|serve|cleanup|migrate> --config <path>\n       dn7-distribution verify --public-key <keyset.json> <mirror> <project> <version|latest|preview> [--platform <os|-> <arch|->]\n       Use - for one unspecified platform dimension.";

fn main() -> ExitCode {
    diagnostics::install();
    run()
}

#[tokio::main]
async fn run() -> ExitCode {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    if let [mode, flag, key, mirror, project, version, rest @ ..] = args.as_slice()
        && mode == "verify"
        && flag == "--public-key"
    {
        let verify = || -> Result<()> {
            let p = project.to_str().ok_or(BAD)?;
            let v = version.to_str().ok_or(BAD)?;
            let platform = match rest {
                [] => None,
                [opt, os, arch] if opt == "--platform" => {
                    Some((os.to_str().ok_or(BAD)?, arch.to_str().ok_or(BAD)?))
                }
                _ => return Err(BAD),
            };
            verify_platform::verify_mirror(Path::new(mirror), Path::new(key), p, v, platform)
        };
        if verify().is_ok() {
            println!("verify OK");
            return ExitCode::SUCCESS;
        }
        eprintln!("mirror verification failed");
        return ExitCode::FAILURE;
    }
    let local;
    let (mode, path) = match args.as_slice() {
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
            ("start", local.as_path())
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!("dn7-distribution {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        [mode, flag, path]
            if flag == "--config"
                && !path.is_empty()
                && matches!(
                    mode.to_str(),
                    Some("check" | "serve" | "cleanup" | "migrate")
                ) =>
        {
            (mode.to_str().unwrap(), Path::new(path))
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let config::Config { server, dn7_id } = match config::load(path) {
        Ok(c) => c,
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
                if let Some(dn7_id) = &dn7_id
                    && dn7_id.credentials().is_err()
                {
                    eprintln!(
                        "Configuration error: invalid DN7 ID credential files or environment"
                    );
                    return ExitCode::from(78);
                }
                if proxy::Policy::load(&server).is_err() {
                    eprintln!("Configuration error: invalid trusted proxy settings");
                    return ExitCode::from(78);
                }
                println!("Configuration OK");
                return ExitCode::SUCCESS;
            }
            return match app::serve(server, dn7_id, tls, mode == "start").await {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("Service error: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        "cleanup" => ops::cleanup(root),
        "migrate" => Store::migrate(root),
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
