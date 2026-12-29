//! Capture a real panic in a child process without adding a crash switch to the server.
#[path = "../src/diagnostics.rs"]
mod diagnostics;

use std::process::Command;

#[inline(never)]
fn deliberate_failure() {
    panic!("private-test-payload");
}

#[test]
fn child() {
    if std::env::var_os("DN7_TEST_PANIC_CHILD").is_some() {
        diagnostics::install();
        deliberate_failure();
    }
}

#[test]
fn fault_addresses_are_automatic_and_do_not_include_the_payload() {
    for env_value in [None, Some("0"), Some("full")] {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "child", "--nocapture"])
            .env("DN7_TEST_PANIC_CHILD", "1")
            .env_remove("RUST_BACKTRACE");
        if let Some(value) = env_value {
            cmd.env("RUST_BACKTRACE", value);
        }
        let output = cmd.output().unwrap();
        assert!(!output.status.success());
        let err = String::from_utf8(output.stderr).unwrap();
        assert!(!err.contains("private-test-payload"));
        let logs: Vec<_> = err
            .lines()
            .filter(|s| s.starts_with("dn7-panic "))
            .collect();
        assert_eq!(logs.len(), 1, "{err}");
        let line = logs[0];
        assert!(line.contains(concat!("version=", env!("CARGO_PKG_VERSION"))));
        assert!(line.contains(&format!("arch={}", std::env::consts::ARCH)));
        assert!(line.contains("at=panic_trace.rs:"));
        assert!(!line.contains("/"));
        assert!(line.contains(" mode=link "));
        assert!(line.contains(" truncated=false "));
        assert!(!line.contains("build_id=unknown"));
        let pcs = line.split_once(" pcs=").unwrap().1;
        assert!(pcs.split(',').count() >= 3);
        for pc in pcs.split(',') {
            assert!(usize::from_str_radix(pc.strip_prefix("0x").unwrap(), 16).unwrap() > 0);
        }
        #[cfg(target_os = "linux")]
        if env_value.is_none() {
            check_linux_mapping(line, pcs);
        }
    }
}

// Use the real executable and symbol table on the native Linux runners.
#[cfg(target_os = "linux")]
fn check_linux_mapping(line: &str, pcs: &str) {
    let exe = std::env::current_exe().unwrap();
    let id = line
        .split_once("build_id=")
        .unwrap()
        .1
        .split(' ')
        .next()
        .unwrap();
    let elf = Command::new("readelf")
        .arg("-n")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(elf.status.success());
    assert!(String::from_utf8_lossy(&elf.stdout).contains(&format!("Build ID: {id}")));
    let symbols = Command::new("addr2line")
        .args(["-Cfi", "-e"])
        .arg(exe)
        .args(pcs.split(','))
        .output()
        .unwrap();
    assert!(symbols.status.success());
    let locations = String::from_utf8(symbols.stdout).unwrap();
    assert!(locations.contains("deliberate_failure"), "{locations}");
    assert!(locations.contains("tests/panic_trace.rs:"), "{locations}");
}
