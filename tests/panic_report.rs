//! Exercise the production panic hook in a separate process.
#[path = "../src/diagnostics.rs"]
mod diagnostics;

use std::{env::consts, process::Command};

#[test]
fn child() {
    if std::env::var_os("DN7_TEST_PANIC_CHILD").is_some() {
        diagnostics::install();
        panic!("private-test-payload\nsecond line");
    }
}

#[test]
fn panic_reports_only_version_platform_and_source_location() {
    for backtrace in [None, Some("0"), Some("full")] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "child", "--nocapture"])
            .env("DN7_TEST_PANIC_CHILD", "1")
            .env_remove("RUST_BACKTRACE");
        if let Some(value) = backtrace {
            child.env("RUST_BACKTRACE", value);
        }
        let output = child.output().unwrap();
        assert!(!output.status.success());
        let err = String::from_utf8(output.stderr).unwrap();
        let prefix = format!(
            "dn7-panic version={} os={} arch={} at=panic_report.rs:",
            env!("CARGO_PKG_VERSION"),
            consts::OS,
            consts::ARCH
        );
        let location = err.trim_end().strip_prefix(&prefix).expect(&err);
        let (line, column) = location.split_once(':').expect(&err);
        assert!(line.parse::<u32>().is_ok_and(|n| n > 0), "{err}");
        assert!(column.parse::<u32>().is_ok_and(|n| n > 0), "{err}");
    }
}
