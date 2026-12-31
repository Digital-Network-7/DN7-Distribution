//! CI only. Docker resources belong exclusively to this smoke test.
use std::{
    io::{Read, Write},
    net::TcpStream,
    process::Command,
    thread,
    time::Duration,
};

fn docker(args: &[&str]) -> String {
    let output = Command::new("docker").args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

struct Sandbox {
    image: String,
    volume: String,
    server: Option<String>,
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let remove = |args: &[&str]| {
            let _ = Command::new("docker").args(args).output();
        };
        if let Some(server) = &self.server {
            remove(&["rm", "-f", server]);
        }
        remove(&["volume", "rm", &self.volume]);
        remove(&["image", "rm", &self.image]);
    }
}

fn request(address: &str, path: &str) -> String {
    for _ in 0..60 {
        if let Ok(mut stream) = TcpStream::connect(address) {
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut response = String::new();
            if write!(
                stream,
                "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
            )
            .is_ok()
                && stream.read_to_string(&mut response).is_ok()
                && !response.is_empty()
            {
                return response;
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
    panic!("test container did not become ready");
}

#[test]
#[ignore = "requires an isolated Docker runner"]
fn standalone_container_starts_without_password_initialization() {
    let mut sandbox = Sandbox {
        image: format!("dn7-distribution:test-{}", std::process::id()),
        volume: docker(&["volume", "create"]),
        server: None,
    };
    docker(&["build", "-t", &sandbox.image, "."]);
    let server = docker(&[
        "run",
        "-d",
        "-p",
        "127.0.0.1::8080",
        "-v",
        &format!("{}:/data", sandbox.volume),
        &sandbox.image,
    ]);
    sandbox.server = Some(server.clone());
    let address = docker(&["port", &server, "8080/tcp"]);
    assert!(address.starts_with("127.0.0.1:"));
    let health = request(&address, "/healthz");
    assert!(health.starts_with("HTTP/1.1 200") && health.ends_with("ok\n"));
    assert!(request(&address, "/").contains("/assets/download.css"));
    let admin = request(&address, "/admin/");
    assert!(admin.starts_with("HTTP/1.1 403") || admin.starts_with("HTTP/1.1 503"));
    assert!(!admin.contains("type=\"password\""));
    docker(&["stop", &server]);
    assert_eq!(
        docker(&["inspect", "-f", "{{.State.ExitCode}}", &server]),
        "0"
    );
}
