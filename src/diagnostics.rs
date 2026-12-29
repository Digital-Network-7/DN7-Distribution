//! Report a Rust panic without disclosing the payload or local build paths.
use std::{env::consts, io::Write as _, panic};

pub fn install() {
    panic::set_hook(Box::new(|info| {
        let (file, line, column) = info.location().map_or(("unknown", 0, 0), |loc| {
            let name = loc.file().rsplit(['/', '\\']).next().unwrap_or("unknown");
            (name, loc.line(), loc.column())
        });
        // Ignore write errors to avoid a second panic if stderr is closed.
        let _ = writeln!(
            std::io::stderr().lock(),
            "dn7-panic version={} os={} arch={} at={file}:{line}:{column}",
            env!("CARGO_PKG_VERSION"),
            consts::OS,
            consts::ARCH
        );
    }));
}
