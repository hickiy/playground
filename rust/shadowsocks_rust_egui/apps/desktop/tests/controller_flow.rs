use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use shadowsocks::{
    config::{ServerAddr, ServerConfig},
    crypto::CipherKind,
};
use shadowsocks_service::server::ServerBuilder;
use ss_client::{
    controller::{ControllerClient, ControllerParams},
    paths::AppPaths,
};
use ss_client_core::{
    AppConfig, AppSnapshot, Autostart, Command, ConfigStore, ConnectionState, ControllerEvent,
    FileConfigStore, FileJournalStore, JournalStore, PlatformCapabilities, PlatformError,
    ProbeState, Profile, RestoreJournal, RestoreOutcome, SecretStore, Settings, SystemProxy,
    SystemProxyConfig, SystemProxyMode, SystemProxySnapshot,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};
use uuid::Uuid;

const PASSWORD: &str = "controller-test-password";

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn localhost(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
}

async fn start_ss_server(port: u16, password: &str) -> JoinHandle<()> {
    let config = ServerConfig::new(
        ServerAddr::SocketAddr(localhost(port)),
        password,
        CipherKind::AES_256_GCM,
    )
    .unwrap();
    let server = ServerBuilder::new(config).build().await.unwrap();
    tokio::spawn(async move {
        let _ = server.run().await;
    })
}

async fn start_http_origin() -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await;
            });
        }
    });
    (port, handle)
}

#[derive(Default)]
struct SecretState {
    values: HashMap<Uuid, String>,
    fail_set: bool,
}

#[derive(Clone, Default)]
struct FakeSecrets {
    state: Arc<Mutex<SecretState>>,
}

impl FakeSecrets {
    fn insert(&self, id: Uuid, secret: &str) {
        self.state
            .lock()
            .unwrap()
            .values
            .insert(id, secret.to_owned());
    }

    fn set_fail_set(&self, fail: bool) {
        self.state.lock().unwrap().fail_set = fail;
    }
}

impl SecretStore for FakeSecrets {
    fn set(&self, profile_id: Uuid, secret: &str) -> Result<(), PlatformError> {
        let mut state = self.state.lock().unwrap();
        if state.fail_set {
            return Err(PlatformError::new("模拟凭据库写入失败"));
        }
        state.values.insert(profile_id, secret.to_owned());
        Ok(())
    }

    fn get(&self, profile_id: Uuid) -> Result<Option<String>, PlatformError> {
        Ok(self.state.lock().unwrap().values.get(&profile_id).cloned())
    }

    fn delete(&self, profile_id: Uuid) -> Result<(), PlatformError> {
        self.state.lock().unwrap().values.remove(&profile_id);
        Ok(())
    }
}

struct ProxyState {
    values: serde_json::Value,
    fail_apply: Option<String>,
    fail_restore: Option<String>,
    fail_current: Option<String>,
    apply_calls: usize,
    restore_calls: usize,
}

#[derive(Clone)]
struct FakeSystemProxy {
    state: Arc<Mutex<ProxyState>>,
}

impl FakeSystemProxy {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(ProxyState {
                values: serde_json::json!({
                    "ProxyEnable": 0,
                    "ProxyServer": "old.proxy:8080",
                    "ProxyOverride": "old-bypass",
                    "AutoConfigURL": null,
                    "AutoDetect": 1,
                }),
                fail_apply: None,
                fail_restore: None,
                fail_current: None,
                apply_calls: 0,
                restore_calls: 0,
            })),
        }
    }

    fn values(&self) -> serde_json::Value {
        self.state.lock().unwrap().values.clone()
    }

    fn set_apply_failure(&self, failure: Option<&str>) {
        self.state.lock().unwrap().fail_apply = failure.map(ToOwned::to_owned);
    }

    fn set_restore_failure(&self, failure: Option<&str>) {
        self.state.lock().unwrap().fail_restore = failure.map(ToOwned::to_owned);
    }

    fn set_external_proxy(&self, values: serde_json::Value) {
        self.state.lock().unwrap().values = values;
    }
}

fn apply_system_proxy_config(values: &mut serde_json::Value, config: &SystemProxyConfig) {
    let object = values.as_object_mut().unwrap();
    match config.mode {
        SystemProxyMode::Manual => {
            let server = format!("http=127.0.0.1:{0};https=127.0.0.1:{0}", config.http_port);
            object.insert("ProxyEnable".to_owned(), serde_json::json!(1));
            object.insert("ProxyServer".to_owned(), serde_json::json!(server));
            object.insert(
                "ProxyOverride".to_owned(),
                serde_json::json!(config.bypass.join(";")),
            );
        }
        SystemProxyMode::Pac => {
            let server = format!("http=127.0.0.1:{0};https=127.0.0.1:{0}", config.http_port);
            object.insert(
                "AutoConfigURL".to_owned(),
                serde_json::json!(config.pac_url.clone().unwrap_or_default()),
            );
            object.insert("ProxyEnable".to_owned(), serde_json::json!(1));
            object.insert("ProxyServer".to_owned(), serde_json::json!(server));
            object.insert(
                "ProxyOverride".to_owned(),
                serde_json::json!(config.bypass.join(";")),
            );
            object.insert("AutoDetect".to_owned(), serde_json::json!(0));
        }
    }
}

impl SystemProxy for FakeSystemProxy {
    fn snapshot(&self) -> Result<SystemProxySnapshot, PlatformError> {
        Ok(SystemProxySnapshot(self.values()))
    }

    fn expected_applied(
        &self,
        config: &SystemProxyConfig,
    ) -> Result<SystemProxySnapshot, PlatformError> {
        let mut values = self.values();
        apply_system_proxy_config(&mut values, config);
        Ok(SystemProxySnapshot(values))
    }

    fn apply(&self, config: &SystemProxyConfig) -> Result<SystemProxySnapshot, PlatformError> {
        let mut state = self.state.lock().unwrap();
        state.apply_calls += 1;
        if let Some(error) = state.fail_apply.clone() {
            return Err(PlatformError::new(error));
        }
        let mut values = state.values.clone();
        apply_system_proxy_config(&mut values, config);
        state.values = values.clone();
        Ok(SystemProxySnapshot(values))
    }

    fn restore(&self, snapshot: &SystemProxySnapshot) -> Result<(), PlatformError> {
        let mut state = self.state.lock().unwrap();
        state.restore_calls += 1;
        if let Some(error) = state.fail_restore.clone() {
            return Err(PlatformError::new(error));
        }
        state.values = snapshot.0.clone();
        Ok(())
    }

    fn current(&self) -> Result<SystemProxySnapshot, PlatformError> {
        let state = self.state.lock().unwrap();
        if let Some(error) = state.fail_current.clone() {
            return Err(PlatformError::new(error));
        }
        Ok(SystemProxySnapshot(state.values.clone()))
    }

    fn restore_unless_modified(
        &self,
        applied: &SystemProxySnapshot,
        original: &SystemProxySnapshot,
    ) -> Result<RestoreOutcome, PlatformError> {
        let mut state = self.state.lock().unwrap();
        state.restore_calls += 1;
        if let Some(error) = state.fail_restore.clone() {
            return Err(PlatformError::new(error));
        }
        let mut external_change_kept = false;
        if let (Some(current), Some(applied), Some(original)) = (
            state.values.as_object_mut(),
            applied.0.as_object(),
            original.0.as_object(),
        ) {
            for (name, current_value) in current.iter_mut() {
                let (Some(applied_value), Some(original_value)) =
                    (applied.get(name), original.get(name))
                else {
                    continue;
                };
                if current_value == applied_value {
                    *current_value = original_value.clone();
                } else if current_value != original_value {
                    external_change_kept = true;
                }
            }
        }
        Ok(RestoreOutcome {
            external_change_kept,
        })
    }
}

#[derive(Default)]
struct AutostartState {
    enabled: bool,
    calls: usize,
}

#[derive(Clone, Default)]
struct FakeAutostart {
    state: Arc<Mutex<AutostartState>>,
}

impl Autostart for FakeAutostart {
    fn is_enabled(&self) -> Result<bool, PlatformError> {
        Ok(self.state.lock().unwrap().enabled)
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), PlatformError> {
        let mut state = self.state.lock().unwrap();
        state.enabled = enabled;
        state.calls += 1;
        Ok(())
    }
}

struct Harness {
    _tempdir: TempDir,
    paths: AppPaths,
    config_store: Arc<FileConfigStore>,
    journal_store: Arc<FileJournalStore>,
    secrets: FakeSecrets,
    proxy: FakeSystemProxy,
    autostart: FakeAutostart,
    config_path: String,
}

impl Harness {
    fn new() -> Self {
        let tempdir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_test(tempdir.path().to_path_buf());
        let config_store = Arc::new(FileConfigStore::new(&paths.config_file));
        let journal_store = Arc::new(FileJournalStore::new(&paths.journal_file));
        let config_path = paths.config_file.display().to_string();
        Self {
            _tempdir: tempdir,
            paths,
            config_store,
            journal_store,
            secrets: FakeSecrets::default(),
            proxy: FakeSystemProxy::new(),
            autostart: FakeAutostart::default(),
            config_path,
        }
    }

    fn spawn(&self) -> (ControllerClient, Arc<AtomicUsize>) {
        let wake_count = Arc::new(AtomicUsize::new(0));
        let counter = wake_count.clone();
        let wake = Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let client = ControllerClient::spawn(
            ControllerParams {
                config_store: self.config_store.clone(),
                journal_store: self.journal_store.clone(),
                secrets: Arc::new(self.secrets.clone()),
                system_proxy: Arc::new(self.proxy.clone()),
                autostart: Arc::new(self.autostart.clone()),
                capabilities: PlatformCapabilities {
                    system_proxy: true,
                    autostart: true,
                },
                config_path: self.config_path.clone(),
                log_dir: self.paths.log_dir.display().to_string(),
            },
            &tokio::runtime::Handle::current(),
            wake,
        );
        (client, wake_count)
    }

    fn save_config(&self, config: &AppConfig) {
        self.config_store.save(config).unwrap();
    }
}

fn wait_snapshot(
    client: &ControllerClient,
    timeout: Duration,
    predicate: impl Fn(&AppSnapshot) -> bool,
) -> AppSnapshot {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("timed out waiting for controller snapshot");
        let event = client
            .recv_timeout(remaining)
            .unwrap_or_else(|err| panic!("controller event timeout: {err}"));
        match event {
            ControllerEvent::Snapshot(snapshot) => {
                if predicate(&snapshot) {
                    return *snapshot;
                }
            }
            ControllerEvent::CopyText(_) => {}
            ControllerEvent::Exit => panic!("controller exited unexpectedly"),
        }
    }
}

fn drain_events(client: &ControllerClient) {
    while client.try_recv().is_some() {}
}

fn profile(name: &str, port: u16) -> Profile {
    Profile::new(name, "127.0.0.1", port, "aes-256-gcm")
}

fn connect_ready_config(
    profile: Profile,
    socks_port: u16,
    http_port: u16,
    probe_url: String,
) -> AppConfig {
    let settings = Settings {
        local_socks_port: socks_port,
        local_http_port: http_port,
        auto_system_proxy: true,
        system_proxy_mode: SystemProxyMode::Manual,
        probe_url,
        ..Settings::default()
    };
    AppConfig {
        schema_version: 1,
        profiles: vec![profile],
        settings: Settings {
            last_selected_profile: None,
            ..settings
        },
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn emits_initial_snapshot_and_saves_profile_with_secret() {
    let harness = Harness::new();
    let (client, wakes) = harness.spawn();

    let initial = wait_snapshot(&client, Duration::from_secs(2), |_| true);
    assert!(wakes.load(Ordering::SeqCst) >= 1);
    assert!(initial.profiles.is_empty());
    assert_eq!(initial.connection, ConnectionState::Disconnected);

    let new_profile = profile("Tokyo", 8388);
    drain_events(&client);
    client
        .send(Command::SaveProfile {
            profile: new_profile.clone(),
            secret: Some(PASSWORD.to_owned()),
        })
        .unwrap();
    let saved = wait_snapshot(&client, Duration::from_secs(2), |snapshot| {
        snapshot
            .profiles
            .iter()
            .any(|item| item.id == new_profile.id)
    });
    assert_eq!(saved.selected_profile, Some(new_profile.id));
    assert!(saved.has_secret(new_profile.id));
    assert_eq!(
        harness
            .secrets
            .state
            .lock()
            .unwrap()
            .values
            .get(&new_profile.id)
            .map(String::as_str),
        Some(PASSWORD)
    );

    let reloaded = harness.config_store.load().unwrap();
    assert_eq!(reloaded.profiles.len(), 1);
    assert_eq!(reloaded.profiles[0].name, "Tokyo");
    assert_eq!(
        reloaded.settings.last_selected_profile,
        Some(new_profile.id)
    );
    assert!(
        !std::fs::read_to_string(&harness.paths.config_file)
            .unwrap()
            .contains(PASSWORD)
    );

    // Updating without a new secret keeps the stored secret.
    let mut renamed = new_profile.clone();
    renamed.name = "Tokyo 2".to_owned();
    drain_events(&client);
    client
        .send(Command::SaveProfile {
            profile: renamed.clone(),
            secret: None,
        })
        .unwrap();
    let updated = wait_snapshot(&client, Duration::from_secs(2), |snapshot| {
        snapshot
            .profile(new_profile.id)
            .is_some_and(|item| item.name == "Tokyo 2")
    });
    assert!(updated.has_secret(new_profile.id));
    assert_eq!(
        harness
            .secrets
            .state
            .lock()
            .unwrap()
            .values
            .get(&new_profile.id)
            .map(String::as_str),
        Some(PASSWORD)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn imports_exports_and_deletes_profile_with_secret() {
    let harness = Harness::new();
    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);

    let source = profile("Imported", 8388);
    let uri = ss_client_engine::export_sip002(&source, PASSWORD).unwrap();
    drain_events(&client);
    client.send(Command::ImportSip002 { uri }).unwrap();
    let imported = wait_snapshot(&client, Duration::from_secs(2), |snapshot| {
        snapshot.profiles.len() == 1
    });
    let id = imported.profiles[0].id;
    assert_eq!(imported.profiles[0].name, "Imported");
    assert!(imported.has_secret(id));
    assert_eq!(
        harness
            .secrets
            .state
            .lock()
            .unwrap()
            .values
            .get(&id)
            .map(String::as_str),
        Some(PASSWORD)
    );

    drain_events(&client);
    client.send(Command::ExportSip002 { id }).unwrap();
    let exported = wait_snapshot(&client, Duration::from_secs(2), |snapshot| {
        snapshot
            .notice
            .as_ref()
            .is_some_and(|notice| notice.message.contains("已复制"))
    });
    assert!(exported.has_secret(id));
    match client.recv_timeout(Duration::from_secs(2)).unwrap() {
        ControllerEvent::CopyText(uri) => {
            let parsed = ss_client_engine::parse_sip002(&uri).unwrap();
            assert_eq!(parsed.profile.name, "Imported");
            assert_eq!(parsed.secret, PASSWORD);
        }
        other => panic!("expected CopyText event, got {other:?}"),
    }

    drain_events(&client);
    client.send(Command::DeleteProfile { id }).unwrap();
    let deleted = wait_snapshot(&client, Duration::from_secs(2), |snapshot| {
        snapshot.profiles.is_empty()
    });
    assert!(!deleted.has_secret(id));
    assert!(
        !harness
            .secrets
            .state
            .lock()
            .unwrap()
            .values
            .contains_key(&id)
    );

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn secret_store_failure_does_not_save_profile() {
    let harness = Harness::new();
    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);

    harness.secrets.set_fail_set(true);
    let new_profile = profile("WillFail", 8388);
    drain_events(&client);
    client
        .send(Command::SaveProfile {
            profile: new_profile.clone(),
            secret: Some(PASSWORD.to_owned()),
        })
        .unwrap();
    let snapshot = wait_snapshot(&client, Duration::from_secs(2), |snapshot| {
        snapshot.notice.is_some()
    });
    assert!(snapshot.profiles.is_empty());
    assert!(snapshot.notice.unwrap().message.contains("保存密码失败"));
    assert!(harness.config_store.load().unwrap().profiles.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn startup_restores_matching_pending_journal() {
    let harness = Harness::new();
    let original = harness.proxy.snapshot().unwrap();
    let applied = harness.proxy.expected_applied(&SystemProxyConfig {
        mode: SystemProxyMode::Manual,
        http_port: 1080,
        bypass: vec!["localhost".to_owned()],
        pac_url: None,
    });
    let applied = applied.unwrap();
    // Simulate a crash after applying the proxy: registry values equal applied.
    harness.proxy.set_external_proxy(applied.0.clone());
    assert_eq!(harness.proxy.current().unwrap(), applied);
    harness
        .journal_store
        .save(&RestoreJournal::new(original.clone(), applied))
        .unwrap();

    let (client, _) = harness.spawn();
    let snapshot = wait_snapshot(&client, Duration::from_secs(2), |_| true);
    assert!(
        snapshot
            .notice
            .as_ref()
            .is_some_and(|n| n.message.contains("已恢复"))
    );
    assert_eq!(harness.proxy.current().unwrap(), original);
    assert!(!snapshot.proxy_recovery_pending);
    assert!(harness.journal_store.load().unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn startup_does_not_overwrite_external_proxy_change() {
    let harness = Harness::new();
    let original = harness.proxy.snapshot().unwrap();
    let applied = harness
        .proxy
        .expected_applied(&SystemProxyConfig {
            mode: SystemProxyMode::Manual,
            http_port: 1080,
            bypass: vec!["localhost".to_owned()],
            pac_url: None,
        })
        .unwrap();
    let external = serde_json::json!({
        "ProxyEnable": 1,
        "ProxyServer": "manual.proxy:3128",
        "ProxyOverride": "manual",
        "AutoConfigURL": null,
        "AutoDetect": 1,
    });
    harness.proxy.set_external_proxy(external.clone());
    harness
        .journal_store
        .save(&RestoreJournal::new(original, applied))
        .unwrap();

    let (client, _) = harness.spawn();
    let snapshot = wait_snapshot(&client, Duration::from_secs(2), |_| true);
    let values = harness.proxy.values();
    assert_eq!(
        values["ProxyServer"],
        serde_json::json!("manual.proxy:3128")
    );
    assert_eq!(values["ProxyOverride"], serde_json::json!("manual"));
    assert_eq!(values["ProxyEnable"], serde_json::json!(0));
    assert!(
        snapshot
            .system_proxy_warning
            .as_deref()
            .is_some_and(|message| message.contains("外部修改"))
    );
    assert!(harness.journal_store.load().unwrap().is_none());
    assert!(!snapshot.proxy_recovery_pending);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connect_and_disconnect_restores_system_proxy_and_probes() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let (origin_port, origin) = start_http_origin().await;
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("Local", ss_port);
    let probe_url = format!("http://127.0.0.1:{origin_port}/generate_204");

    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    harness.save_config(&connect_ready_config(
        profile.clone(),
        socks_port,
        http_port,
        probe_url,
    ));
    let original = harness.proxy.snapshot().unwrap();
    let (client, _) = harness.spawn();
    let initial = wait_snapshot(&client, Duration::from_secs(2), |_| true);
    assert_eq!(initial.selected_profile, Some(profile.id));

    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    let connected = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
    });
    match connected.connection {
        ConnectionState::Connected {
            socks_port: connected_socks,
            http_port: connected_http,
            system_proxy_applied,
            ..
        } => {
            assert_eq!(connected_socks, socks_port);
            assert_eq!(connected_http, http_port);
            assert!(system_proxy_applied);
        }
        other => panic!("unexpected state: {other:?}"),
    }
    let values = harness.proxy.values();
    assert_eq!(values["ProxyEnable"], serde_json::json!(1));
    assert_eq!(
        values["ProxyServer"],
        serde_json::json!(format!(
            "http=127.0.0.1:{http_port};https=127.0.0.1:{http_port}"
        ))
    );
    assert!(
        harness.journal_store.load().unwrap().is_some(),
        "restore journal must be written before applying proxy"
    );

    // Probe the local origin through the proxy.
    let probed = wait_snapshot(&client, Duration::from_secs(12), |snapshot| {
        matches!(
            snapshot.probe,
            ProbeState::Success { .. } | ProbeState::Failed { .. }
        )
    });
    match probed.probe {
        ProbeState::Success { status, .. } => assert_eq!(status, 200),
        ProbeState::Failed { message, .. } => panic!("probe failed unexpectedly: {message}"),
        other => panic!("unexpected probe state: {other:?}"),
    }

    drain_events(&client);
    client.send(Command::Disconnect).unwrap();
    let disconnected = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection == ConnectionState::Disconnected
    });
    assert!(!disconnected.proxy_recovery_pending);
    assert_eq!(harness.proxy.current().unwrap(), original);
    assert!(harness.journal_store.load().unwrap().is_none());

    // Local ports are released after disconnect.
    std::net::TcpListener::bind(localhost(socks_port)).unwrap();
    std::net::TcpListener::bind(localhost(http_port)).unwrap();

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
    origin.abort();
    ss_server.abort();
}

async fn fetch_http_url(url: &str) -> String {
    let rest = url.strip_prefix("http://").unwrap();
    let (addr, path) = rest.split_once('/').unwrap();
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!("GET /{path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK"));
    response.split_once("\r\n\r\n").unwrap().1.to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connect_with_default_pac_mode_replaces_existing_pac_and_restores() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let (origin_port, origin) = start_http_origin().await;
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("PacDefault", ss_port);
    let probe_url = format!("http://127.0.0.1:{origin_port}/generate_204");

    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    let mut config = connect_ready_config(profile.clone(), socks_port, http_port, probe_url);
    config.settings.system_proxy_mode = SystemProxyMode::Pac;
    config.settings.pac_whitelist = vec![
        "localhost".to_owned(),
        "127.*".to_owned(),
        "<local>".to_owned(),
    ];
    harness.save_config(&config);
    let original = SystemProxySnapshot(serde_json::json!({
        "ProxyEnable": 1,
        "ProxyServer": "old.proxy:8080",
        "ProxyOverride": "old-bypass",
        "AutoConfigURL": "http://corp.example/proxy.pac",
        "AutoDetect": 1,
    }));
    harness.proxy.set_external_proxy(original.0.clone());

    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);
    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    let connected = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
    });
    assert!(matches!(
        connected.connection,
        ConnectionState::Connected {
            system_proxy_applied: true,
            ..
        }
    ));

    let values = harness.proxy.values();
    let pac_url = values["AutoConfigURL"].as_str().unwrap().to_owned();
    assert!(pac_url.starts_with("http://127.0.0.1:"));
    assert!(pac_url.ends_with("/proxy.pac"));
    assert_eq!(values["ProxyEnable"], serde_json::json!(1));
    assert_eq!(values["AutoDetect"], serde_json::json!(0));
    assert_eq!(
        values["ProxyServer"],
        serde_json::json!(format!(
            "http=127.0.0.1:{http_port};https=127.0.0.1:{http_port}"
        ))
    );
    assert_eq!(
        values["ProxyOverride"],
        serde_json::json!("localhost;127.*;10.*;172.16.*;192.168.*;<local>")
    );
    assert!(harness.journal_store.load().unwrap().is_some());

    let script = fetch_http_url(&pac_url).await;
    assert!(script.contains("isPlainHostName(host)"));
    assert!(script.contains("shExpMatch(host, \"localhost\")"));
    assert!(script.contains("shExpMatch(host, \"127.*\")"));
    assert!(script.contains(&format!("return \"PROXY 127.0.0.1:{http_port}\";")));
    assert!(script.contains("return \"DIRECT\";"));

    let pac_port: u16 = pac_url
        .strip_prefix("http://127.0.0.1:")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .parse()
        .unwrap();

    drain_events(&client);
    client.send(Command::Disconnect).unwrap();
    let disconnected = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection == ConnectionState::Disconnected
    });
    assert!(!disconnected.proxy_recovery_pending);
    assert_eq!(harness.proxy.current().unwrap(), original);
    assert!(harness.journal_store.load().unwrap().is_none());
    std::net::TcpListener::bind(localhost(pac_port)).unwrap();

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
    origin.abort();
    ss_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connect_with_pac_whitelist_mode_proxies_only_matching_hosts() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let (origin_port, origin) = start_http_origin().await;
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("PacWhitelist", ss_port);
    let probe_url = format!("http://127.0.0.1:{origin_port}/generate_204");

    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    let mut config = connect_ready_config(profile.clone(), socks_port, http_port, probe_url);
    config.settings.system_proxy_mode = SystemProxyMode::Pac;
    config.settings.pac_whitelist = vec!["*.example.com".to_owned(), "example.org".to_owned()];
    harness.save_config(&config);

    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);
    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
    });

    let pac_url = harness.proxy.values()["AutoConfigURL"]
        .as_str()
        .unwrap()
        .to_owned();
    let script = fetch_http_url(&pac_url).await;
    // The probe host (127.0.0.1) is always added first and cannot be removed.
    assert!(script.contains(&format!(
        "if (shExpMatch(host, \"127.0.0.1\") || shExpMatch(host, \"*.example.com\") || shExpMatch(host, \"example.org\")) return \"PROXY 127.0.0.1:{http_port}\";"
    )));
    assert!(
        script.find("PROXY 127.0.0.1").unwrap() < script.find("return \"DIRECT\";").unwrap(),
        "whitelist fallback must be DIRECT: {script}"
    );
    assert!(!script.contains("isPlainHostName(host)"));

    drain_events(&client);
    client.send(Command::Disconnect).unwrap();
    wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection == ConnectionState::Disconnected
    });

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
    origin.abort();
    ss_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_failure_does_not_disconnect() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let unreachable_port = free_port();
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("ProbeFail", ss_port);
    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    harness.save_config(&connect_ready_config(
        profile.clone(),
        socks_port,
        http_port,
        format!("http://127.0.0.1:{unreachable_port}/"),
    ));

    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);
    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
    });
    let failed = wait_snapshot(&client, Duration::from_secs(12), |snapshot| {
        matches!(snapshot.probe, ProbeState::Failed { .. })
    });
    assert!(failed.connection.is_connected());
    assert!(
        failed.notice.is_none()
            || failed
                .notice
                .as_ref()
                .is_some_and(|n| !n.message.contains("断开"))
    );

    drain_events(&client);
    client.send(Command::Disconnect).unwrap();
    wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection == ConnectionState::Disconnected
    });
    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
    ss_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connect_proxy_apply_failure_rolls_back_and_releases_ports() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let (origin_port, origin) = start_http_origin().await;
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("ApplyFail", ss_port);
    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    harness.save_config(&connect_ready_config(
        profile.clone(),
        socks_port,
        http_port,
        format!("http://127.0.0.1:{origin_port}/"),
    ));
    let original = harness.proxy.snapshot().unwrap();
    harness
        .proxy
        .set_apply_failure(Some("模拟系统代理写入失败"));

    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);
    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    let failed = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection == ConnectionState::Disconnected && snapshot.notice.is_some()
    });
    assert!(
        failed
            .notice
            .as_ref()
            .unwrap()
            .message
            .contains("应用系统代理失败")
    );
    assert_eq!(harness.proxy.current().unwrap(), original);
    assert!(harness.journal_store.load().unwrap().is_none());
    std::net::TcpListener::bind(localhost(socks_port)).unwrap();
    std::net::TcpListener::bind(localhost(http_port)).unwrap();

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
    origin.abort();
    ss_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnect_restore_failure_keeps_proxy_running_until_retry() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let (origin_port, origin) = start_http_origin().await;
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("RestoreFail", ss_port);
    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    harness.save_config(&connect_ready_config(
        profile.clone(),
        socks_port,
        http_port,
        format!("http://127.0.0.1:{origin_port}/"),
    ));
    let original = harness.proxy.snapshot().unwrap();

    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);
    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
    });

    harness
        .proxy
        .set_restore_failure(Some("模拟系统代理恢复失败"));
    drain_events(&client);
    client.send(Command::Disconnect).unwrap();
    let failed = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
            && snapshot
                .system_proxy_warning
                .as_deref()
                .is_some_and(|message| message.contains("恢复失败"))
    });
    assert!(failed.notice.is_some());
    assert!(harness.journal_store.load().unwrap().is_some());
    let values = harness.proxy.values();
    assert_eq!(values["ProxyEnable"], serde_json::json!(1));
    // Local port is still listening because engine stays alive.
    std::net::TcpListener::bind(localhost(http_port))
        .expect_err("local proxy should still hold the port");

    harness.proxy.set_restore_failure(None);
    drain_events(&client);
    client.send(Command::Disconnect).unwrap();
    let disconnected = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection == ConnectionState::Disconnected
    });
    assert!(!disconnected.proxy_recovery_pending);
    assert_eq!(harness.proxy.current().unwrap(), original);
    assert!(harness.journal_store.load().unwrap().is_none());
    std::net::TcpListener::bind(localhost(http_port)).unwrap();

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
    origin.abort();
    ss_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnect_detects_external_proxy_change_and_does_not_overwrite() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let (origin_port, origin) = start_http_origin().await;
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("ExternalChange", ss_port);
    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    harness.save_config(&connect_ready_config(
        profile.clone(),
        socks_port,
        http_port,
        format!("http://127.0.0.1:{origin_port}/"),
    ));

    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);
    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
    });

    let mut external = harness.proxy.values();
    external["ProxyServer"] = serde_json::json!("manual.proxy:3128");
    harness.proxy.set_external_proxy(external.clone());

    drain_events(&client);
    client.send(Command::Disconnect).unwrap();
    let disconnected = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection == ConnectionState::Disconnected
    });
    let values = harness.proxy.values();
    assert_eq!(
        values["ProxyServer"],
        serde_json::json!("manual.proxy:3128")
    );
    assert_eq!(values["ProxyEnable"], serde_json::json!(0));
    assert_eq!(values["ProxyOverride"], serde_json::json!("old-bypass"));
    assert!(
        disconnected
            .system_proxy_warning
            .as_deref()
            .is_some_and(|message| message.contains("外部修改"))
    );
    assert!(harness.journal_store.load().unwrap().is_none());

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
    origin.abort();
    ss_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnect_restores_own_values_after_external_reset_to_original() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let (origin_port, origin) = start_http_origin().await;
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("ExternalReset", ss_port);

    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    let mut config = connect_ready_config(
        profile.clone(),
        socks_port,
        http_port,
        format!("http://127.0.0.1:{origin_port}/"),
    );
    config.settings.system_proxy_mode = SystemProxyMode::Pac;
    config.settings.pac_whitelist = vec!["*.github.com".to_owned()];
    harness.save_config(&config);
    let original = serde_json::json!({
        "ProxyEnable": 1,
        "ProxyServer": "old.proxy:8080",
        "ProxyOverride": "old-bypass",
        "AutoConfigURL": "http://corp.example/proxy.pac",
        "AutoDetect": 1,
    });
    harness.proxy.set_external_proxy(original.clone());

    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);
    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
    });

    // Another program (e.g. a corporate proxy agent) resets some values to the original ones
    // while the client stays connected.
    harness.proxy.set_external_proxy(serde_json::json!({
        "ProxyEnable": 1,
        "ProxyServer": format!(
            "http=127.0.0.1:{http_port};https=127.0.0.1:{http_port}"
        ),
        "ProxyOverride": "old-bypass",
        "AutoConfigURL": harness.proxy.values()["AutoConfigURL"].clone(),
        "AutoDetect": 1,
    }));

    drain_events(&client);
    client.send(Command::Disconnect).unwrap();
    let disconnected = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection == ConnectionState::Disconnected
    });
    assert_eq!(harness.proxy.values(), original);
    assert!(disconnected.system_proxy_warning.is_none());
    assert!(
        disconnected
            .notice
            .as_ref()
            .is_some_and(|notice| notice.message.contains("已断开连接"))
    );
    assert!(harness.journal_store.load().unwrap().is_none());

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
    origin.abort();
    ss_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retry_proxy_recovery_after_startup_failure() {
    let harness = Harness::new();
    let original = harness.proxy.snapshot().unwrap();
    let applied = harness
        .proxy
        .expected_applied(&SystemProxyConfig {
            mode: SystemProxyMode::Manual,
            http_port: 1080,
            bypass: vec!["localhost".to_owned()],
            pac_url: None,
        })
        .unwrap();
    harness.proxy.set_external_proxy(applied.0.clone());
    harness
        .journal_store
        .save(&RestoreJournal::new(original.clone(), applied))
        .unwrap();
    harness.proxy.set_restore_failure(Some("模拟恢复失败"));

    let (client, _) = harness.spawn();
    let initial = wait_snapshot(&client, Duration::from_secs(2), |_| true);
    assert!(initial.proxy_recovery_pending);
    assert!(
        initial
            .system_proxy_warning
            .as_deref()
            .is_some_and(|message| message.contains("恢复失败"))
    );
    assert!(harness.journal_store.load().unwrap().is_some());

    harness.proxy.set_restore_failure(None);
    drain_events(&client);
    client.send(Command::RetryProxyRecovery).unwrap();
    let recovered = wait_snapshot(&client, Duration::from_secs(2), |snapshot| {
        !snapshot.proxy_recovery_pending
    });
    assert!(
        recovered
            .notice
            .as_ref()
            .is_some_and(|n| n.message.contains("已恢复"))
    );
    assert_eq!(harness.proxy.current().unwrap(), original);
    assert!(harness.journal_store.load().unwrap().is_none());

    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    assert!(wait_until_exit(&client, Duration::from_secs(2)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_failure_is_reported_and_retry_succeeds() {
    let ss_port = free_port();
    let ss_server = start_ss_server(ss_port, PASSWORD).await;
    let (origin_port, origin) = start_http_origin().await;
    let socks_port = free_port();
    let http_port = free_port();
    let profile = profile("ShutdownFail", ss_port);
    let harness = Harness::new();
    harness.secrets.insert(profile.id, PASSWORD);
    harness.save_config(&connect_ready_config(
        profile.clone(),
        socks_port,
        http_port,
        format!("http://127.0.0.1:{origin_port}/"),
    ));
    let original = harness.proxy.snapshot().unwrap();

    let (client, _) = harness.spawn();
    wait_snapshot(&client, Duration::from_secs(2), |_| true);
    drain_events(&client);
    client.send(Command::Connect { id: profile.id }).unwrap();
    wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected()
    });

    harness.proxy.set_restore_failure(Some("模拟退出恢复失败"));
    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    let failed = wait_snapshot(&client, Duration::from_secs(3), |snapshot| {
        snapshot.connection.is_connected() && snapshot.notice.is_some()
    });
    assert!(failed.notice.unwrap().message.contains("断开失败"));
    assert!(harness.journal_store.load().unwrap().is_some());

    harness.proxy.set_restore_failure(None);
    drain_events(&client);
    client.send(Command::Shutdown).unwrap();
    let exit = wait_until_exit(&client, Duration::from_secs(3));
    assert!(exit);
    assert_eq!(harness.proxy.current().unwrap(), original);
    assert!(harness.journal_store.load().unwrap().is_none());
    origin.abort();
    ss_server.abort();
}

fn wait_until_exit(client: &ControllerClient, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("timed out waiting for controller exit");
        if let ControllerEvent::Exit = client.recv_timeout(remaining).unwrap() {
            return true;
        }
    }
}
