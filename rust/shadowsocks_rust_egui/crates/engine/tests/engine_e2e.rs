use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use shadowsocks::{
    config::{ServerAddr, ServerConfig},
    crypto::CipherKind,
};
use shadowsocks_service::server::ServerBuilder;
use ss_client_core::Profile;
use ss_client_engine::{
    EngineError, LocalPorts, export_sip002, parse_sip002, probe, start_proxy,
    validate_profile_credentials,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::{sleep, timeout},
};

const PASSWORD: &str = "test-password-123";
const METHOD: &str = "aes-256-gcm";

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn local_addr(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
}

async fn start_test_server(port: u16, password: &str) -> JoinHandle<()> {
    let config = ServerConfig::new(
        ServerAddr::SocketAddr(local_addr(port)),
        password,
        CipherKind::AES_256_GCM,
    )
    .unwrap();
    let server = ServerBuilder::new(config).build().await.unwrap();
    tokio::spawn(async move {
        let _ = server.run().await;
    })
}

async fn start_origin_with_response(response: &'static str) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer).await;
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    (port, task)
}

async fn start_origin() -> (u16, JoinHandle<()>) {
    start_origin_with_response(
        "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
    )
    .await
}

async fn wait_port_free(port: u16) {
    for _ in 0..40 {
        if std::net::TcpListener::bind(local_addr(port)).is_ok() {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("port {port} was not released");
}

async fn http_get_via_proxy(proxy_port: u16, url: &str) -> String {
    let mut stream = TcpStream::connect(local_addr(proxy_port)).await.unwrap();
    let host = url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let request = format!("GET {url} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buffer = Vec::new();
    timeout(Duration::from_secs(10), stream.read_to_end(&mut buffer))
        .await
        .expect("HTTP proxy request timed out")
        .unwrap();
    String::from_utf8_lossy(&buffer).into_owned()
}

async fn socks5_get(proxy_port: u16, host: &str, origin_port: u16) -> String {
    let mut stream = TcpStream::connect(local_addr(proxy_port)).await.unwrap();
    stream.write_all(&[5, 1, 0]).await.unwrap();
    let mut greeting = [0u8; 2];
    stream.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting, [5, 0], "SOCKS5 greeting failed");

    let mut request = vec![5, 1, 0, 3, host.len() as u8];
    request.extend_from_slice(host.as_bytes());
    request.extend_from_slice(&origin_port.to_be_bytes());
    stream.write_all(&request).await.unwrap();

    let mut head = [0u8; 4];
    timeout(Duration::from_secs(10), stream.read_exact(&mut head))
        .await
        .expect("SOCKS5 connect timed out")
        .unwrap();
    assert_eq!(head[0], 5);
    assert_eq!(head[1], 0, "SOCKS5 connect failed with code {}", head[1]);

    let address_len = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await.unwrap();
            len[0] as usize
        }
        other => panic!("unexpected SOCKS5 address type {other}"),
    };
    let mut rest = vec![0u8; address_len + 2];
    stream.read_exact(&mut rest).await.unwrap();

    stream
        .write_all(
            format!("GET / HTTP/1.1\r\nHost: {host}:{origin_port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut buffer = Vec::new();
    timeout(Duration::from_secs(10), stream.read_to_end(&mut buffer))
        .await
        .expect("SOCKS5 request timed out")
        .unwrap();
    String::from_utf8_lossy(&buffer).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_and_socks_proxy_end_to_end() {
    let server_port = free_port();
    let server_task = start_test_server(server_port, PASSWORD).await;
    let (origin_port, origin_task) = start_origin().await;
    let ports = LocalPorts {
        socks: free_port(),
        http: free_port(),
    };

    let profile = Profile::new("local-test", "127.0.0.1", server_port, METHOD);
    let (exit_tx, exit_rx) = std::sync::mpsc::channel();
    let running = start_proxy(&profile, PASSWORD, ports, move |message| {
        let _ = exit_tx.send(message);
    })
    .await
    .unwrap();
    assert_eq!(running.ports(), ports);

    let origin_url = format!("http://127.0.0.1:{origin_port}/");
    let http_response = http_get_via_proxy(ports.http, &origin_url).await;
    assert!(
        http_response.contains("200 OK") && http_response.contains("hello"),
        "unexpected HTTP proxy response: {http_response}"
    );

    let socks_response = socks5_get(ports.socks, "localhost", origin_port).await;
    assert!(
        socks_response.contains("200 OK") && socks_response.contains("hello"),
        "unexpected SOCKS5 response: {socks_response}"
    );

    let outcome = probe(ports.http, &origin_url).await.unwrap();
    assert_eq!(outcome.status, 200);

    assert!(
        exit_rx.try_recv().is_err(),
        "proxy should still be running before explicit stop"
    );
    running.stop().await;
    wait_port_free(ports.socks).await;
    wait_port_free(ports.http).await;
    assert!(exit_rx.try_recv().is_err());

    origin_task.abort();
    server_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_reports_non_success_status() {
    let server_port = free_port();
    let server_task = start_test_server(server_port, PASSWORD).await;
    let (origin_port, origin_task) = start_origin_with_response(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
    .await;
    let ports = LocalPorts {
        socks: free_port(),
        http: free_port(),
    };
    let profile = Profile::new("status", "127.0.0.1", server_port, METHOD);
    let running = start_proxy(&profile, PASSWORD, ports, |_| {})
        .await
        .unwrap();

    let url = format!("http://127.0.0.1:{origin_port}/");
    let err = probe(ports.http, &url).await.unwrap_err();
    assert!(
        matches!(err, EngineError::Probe(_)),
        "unexpected error: {err}"
    );
    assert!(err.to_string().contains("503"), "unexpected error: {err}");

    running.stop().await;
    wait_port_free(ports.socks).await;
    wait_port_free(ports.http).await;
    origin_task.abort();
    server_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_password_does_not_yield_success() {
    let server_port = free_port();
    let server_task = start_test_server(server_port, PASSWORD).await;
    let (origin_port, origin_task) = start_origin().await;
    let ports = LocalPorts {
        socks: free_port(),
        http: free_port(),
    };
    let profile = Profile::new("wrong-password", "127.0.0.1", server_port, METHOD);

    let running = start_proxy(&profile, "definitely-wrong-password", ports, |_| {})
        .await
        .unwrap();
    let url = format!("http://127.0.0.1:{origin_port}/");
    let mut stream = TcpStream::connect(local_addr(ports.http)).await.unwrap();
    let request =
        format!("GET {url} HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buffer = Vec::new();
    let result = timeout(Duration::from_secs(12), stream.read_to_end(&mut buffer)).await;
    if let Ok(Ok(_)) = result {
        let response = String::from_utf8_lossy(&buffer);
        assert!(
            !response.contains("200 OK"),
            "wrong password unexpectedly returned success: {response}"
        );
    }

    running.stop().await;
    wait_port_free(ports.socks).await;
    wait_port_free(ports.http).await;
    origin_task.abort();
    server_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_start_stop_releases_ports() {
    let server_port = free_port();
    let server_task = start_test_server(server_port, PASSWORD).await;
    let (origin_port, origin_task) = start_origin().await;
    let ports = LocalPorts {
        socks: free_port(),
        http: free_port(),
    };
    let profile = Profile::new("repeat", "127.0.0.1", server_port, METHOD);
    let url = format!("http://127.0.0.1:{origin_port}/");

    for _ in 0..3 {
        let running = start_proxy(&profile, PASSWORD, ports, |_| {})
            .await
            .unwrap();
        let response = http_get_via_proxy(ports.http, &url).await;
        assert!(response.contains("200 OK"), "{response}");
        running.stop().await;
        wait_port_free(ports.socks).await;
        wait_port_free(ports.http).await;
    }

    origin_task.abort();
    server_task.abort();
}

#[tokio::test]
async fn reports_port_conflict_and_invalid_credentials() {
    let occupied_socks = free_port();
    let _occupied = std::net::TcpListener::bind(local_addr(occupied_socks)).unwrap();
    let profile = Profile::new("conflict", "127.0.0.1", free_port(), METHOD);
    let ports = LocalPorts {
        socks: occupied_socks,
        http: free_port(),
    };
    let err = start_proxy(&profile, PASSWORD, ports, |_| {})
        .await
        .unwrap_err();
    assert!(
        matches!(err, EngineError::PortInUse(_)),
        "unexpected error: {err}"
    );

    let mut bad_method = Profile::new("bad", "127.0.0.1", 8388, "rc4-md5");
    bad_method.method = "rc4-md5".to_owned();
    assert!(matches!(
        validate_profile_credentials(&bad_method, PASSWORD),
        Err(EngineError::Validation(_)) | Err(EngineError::UnsupportedMethod(_))
    ));

    let profile_2022 = Profile::new("2022", "127.0.0.1", 8388, "2022-blake3-aes-128-gcm");
    let err = validate_profile_credentials(&profile_2022, "not-a-valid-base64-key").unwrap_err();
    assert!(
        matches!(err, EngineError::InvalidSecret(_)),
        "unexpected error: {err}"
    );
}

#[test]
fn sip002_round_trip_and_rejects_plugins() {
    let profile = Profile::new("东京节点", "example.com", 8388, METHOD);
    let uri = export_sip002(&profile, PASSWORD).unwrap();
    assert!(uri.starts_with("ss://"), "{uri}");

    let parsed = parse_sip002(&uri).unwrap();
    assert_eq!(parsed.profile.name, "东京节点");
    assert_eq!(parsed.profile.server, "example.com");
    assert_eq!(parsed.profile.port, 8388);
    assert_eq!(parsed.profile.method, METHOD);
    assert_eq!(parsed.secret, PASSWORD);

    let without_fragment = uri.split('#').next().unwrap();
    let with_plugin = format!("{without_fragment}/?plugin=obfs-local%3Bobfs%3Dhttp");
    assert!(matches!(
        parse_sip002(&with_plugin),
        Err(EngineError::UnsupportedPlugin)
    ));
    assert!(matches!(
        parse_sip002("http://example.com"),
        Err(EngineError::InvalidUri(_))
    ));
    assert!(parse_sip002("ss://invalid").is_err());

    let key = "MDEyMzQ1Njc4OWFiY2RlZg==";
    let profile_2022 = Profile::new("2022", "example.com", 8388, "2022-blake3-aes-128-gcm");
    let uri_2022 = export_sip002(&profile_2022, key).unwrap();
    let parsed_2022 = parse_sip002(&uri_2022).unwrap();
    assert_eq!(parsed_2022.profile.method, "2022-blake3-aes-128-gcm");
    assert_eq!(parsed_2022.secret, key);

    let uri_literal = format!("ss://{}@example.com:8388", key);
    assert!(parse_sip002(&uri_literal).is_err());
    assert!(parse_sip002("ss://rc4-md5:password@example.com:8388").is_err());
}
