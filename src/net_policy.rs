//! Guard for the fork's network rule: fastsh itself talks to nothing but loopback.
//!
//! The upstream project shipped an HTTP client (fetch, websearch, self-update). This build
//! removed it. The only sockets left are the dashboard listener on 127.0.0.1 and the
//! loopback port probes of session wait_for. These tests fail when a change brings a
//! network dependency back or opens a socket from a new place.

use std::fs;
use std::path::{Path, PathBuf};

/// Crates that would give the binary an outbound network client, TLS stack or resolver.
const FORBIDDEN_CRATES: &[&str] = &[
    "reqwest",
    "hyper",
    "hyper-util",
    "hyper-tls",
    "h2",
    "ureq",
    "curl",
    "isahc",
    "attohttpc",
    "surf",
    "native-tls",
    "tokio-native-tls",
    "schannel",
    "rustls",
    "tokio-rustls",
    "openssl",
    "openssl-sys",
    "tungstenite",
    "tokio-tungstenite",
    "hickory-resolver",
    "trust-dns-resolver",
    "htmd",
    "html5ever",
    "self_update",
];

/// Source files allowed to use socket types, and why.
const SOCKET_FILES: &[&str] = &[
    // Local dashboard: binds 127.0.0.1 and wakes its own listener.
    "ui.rs",
    // session wait_for=port:N probes Ipv4Addr::LOCALHOST / Ipv6Addr::LOCALHOST.
    "session.rs",
];

const SOCKET_TOKENS: &[&str] = &[
    "std::net",
    "tokio::net",
    "TcpStream",
    "TcpListener",
    "UdpSocket",
    "ToSocketAddrs",
    "lookup_host",
];

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn lockfile_has_no_network_client_tls_or_resolver_crate() {
    let lock = fs::read_to_string(manifest_dir().join("Cargo.lock")).unwrap();
    let names: Vec<&str> = lock
        .lines()
        .filter_map(|l| l.strip_prefix("name = \""))
        .filter_map(|l| l.strip_suffix('"'))
        .collect();
    assert!(names.len() > 50, "Cargo.lock was not parsed");
    for forbidden in FORBIDDEN_CRATES {
        assert!(
            !names.contains(forbidden),
            "Cargo.lock contains '{forbidden}': this build must not gain a network client"
        );
    }
}

#[test]
fn sockets_are_used_only_by_the_loopback_dashboard_and_port_probe() {
    let src = manifest_dir().join("src");
    let mut files = Vec::new();
    rust_sources(&src, &mut files);
    assert!(files.len() > 15, "source tree was not scanned");
    for file in files {
        let rel = file.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        if rel == "net_policy.rs" || SOCKET_FILES.contains(&rel.as_str()) {
            continue;
        }
        let text = fs::read_to_string(&file).unwrap();
        for token in SOCKET_TOKENS {
            assert!(
                !text.contains(token),
                "{rel} uses '{token}': sockets are allowed only in {SOCKET_FILES:?} (loopback only)"
            );
        }
    }
}

#[test]
fn socket_code_never_names_a_remote_host() {
    let src = manifest_dir().join("src");
    for name in SOCKET_FILES {
        let text = fs::read_to_string(src.join(name)).unwrap();
        for (idx, line) in text.lines().enumerate() {
            let binds = line.contains("TcpListener::bind(") || line.contains("UdpSocket::bind(");
            assert!(
                !binds || line.contains("127.0.0.1"),
                "{name}:{}: listener must bind 127.0.0.1 only: {line}",
                idx + 1
            );
            for scheme in ["http://", "https://", "ws://", "wss://"] {
                for (pos, _) in line.match_indices(scheme) {
                    let host = &line[pos + scheme.len()..];
                    // The inline favicon declares the SVG XML namespace; that is a name, not a request.
                    let is_svg_namespace = host.starts_with("www.w3.org/2000/svg");
                    assert!(
                        host.starts_with("127.0.0.1") || host.starts_with("localhost") || is_svg_namespace,
                        "{name}:{}: non-loopback URL: {line}",
                        idx + 1
                    );
                }
            }
        }
    }
}
