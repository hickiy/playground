use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    str::FromStr,
    time::{Duration, Instant},
};

use shadowsocks::{
    config::{ServerAddr, ServerConfig},
    crypto::CipherKind,
};
use shadowsocks_service::config::{
    Config, ConfigType, LocalConfig, LocalInstanceConfig, ProtocolType, ServerInstanceConfig,
};
use ss_client_core::{
    Profile, ValidationError, canonical_method, validate_profile, validate_secret,
};
use tokio::{sync::mpsc, task::JoinHandle};
use tracing::info;

mod pac;
pub use pac::{RunningPacServer, generate_pac_script, start_pac_server};

const SERVER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalPorts {
    pub socks: u16,
    pub http: u16,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("{0}")]
    Validation(#[from] ValidationError),
    #[error("不支持的加密方式: {0}")]
    UnsupportedMethod(String),
    #[error("节点密码或密钥格式无效: {0}")]
    InvalidSecret(String),
    #[error("无法解析 SIP002 URI: {0}")]
    InvalidUri(String),
    #[error("当前版本不支持插件节点")]
    UnsupportedPlugin,
    #[error("本地端口已被占用: {0}")]
    PortInUse(String),
    #[error("本地代理启动失败: {0}")]
    Start(String),
    #[error("{0}")]
    Pac(String),
    #[error("延迟探测失败: {0}")]
    Probe(String),
}

#[derive(Clone)]
pub struct ParsedProfile {
    pub profile: Profile,
    pub secret: String,
}

impl std::fmt::Debug for ParsedProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedProfile")
            .field("profile", &self.profile)
            .field("secret", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutcome {
    pub latency_ms: u64,
    pub status: u16,
}

pub struct RunningProxy {
    socks_port: u16,
    http_port: u16,
    task: JoinHandle<()>,
}

impl std::fmt::Debug for RunningProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunningProxy")
            .field("socks_port", &self.socks_port)
            .field("http_port", &self.http_port)
            .finish()
    }
}

impl RunningProxy {
    pub fn ports(&self) -> LocalPorts {
        LocalPorts {
            socks: self.socks_port,
            http: self.http_port,
        }
    }

    pub async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
        info!(
            socks_port = self.socks_port,
            http_port = self.http_port,
            "本地代理已停止"
        );
    }
}

fn parse_method(method: &str) -> Result<CipherKind, EngineError> {
    let canonical = canonical_method(method)
        .ok_or_else(|| EngineError::UnsupportedMethod(method.to_owned()))?;
    let kind = CipherKind::from_str(canonical)
        .map_err(|_| EngineError::UnsupportedMethod(method.to_owned()))?;
    if !(kind.is_aead() || kind.is_aead_2022()) {
        return Err(EngineError::UnsupportedMethod(method.to_owned()));
    }
    Ok(kind)
}

fn build_server_config(profile: &Profile, secret: &str) -> Result<ServerConfig, EngineError> {
    validate_profile(profile)?;
    validate_secret(secret)?;

    let profile = profile.normalized();
    let method = parse_method(&profile.method)?;
    let host = profile.server.as_str();
    let server_addr = match host.parse::<IpAddr>() {
        Ok(ip) => ServerAddr::SocketAddr(SocketAddr::new(ip, profile.port)),
        Err(_) => ServerAddr::DomainName(host.to_owned(), profile.port),
    };

    let mut server = ServerConfig::new(server_addr, secret.to_owned(), method)
        .map_err(|err| EngineError::InvalidSecret(err.to_string()))?;
    server.set_timeout(SERVER_HANDSHAKE_TIMEOUT);
    Ok(server)
}

pub fn validate_profile_credentials(profile: &Profile, secret: &str) -> Result<(), EngineError> {
    build_server_config(profile, secret).map(|_| ())
}

pub fn parse_sip002(uri: &str) -> Result<ParsedProfile, EngineError> {
    let uri = uri.trim();
    if !uri.starts_with("ss://") {
        return Err(EngineError::InvalidUri("URI 必须以 ss:// 开头".to_owned()));
    }

    let server =
        ServerConfig::from_url(uri).map_err(|err| EngineError::InvalidUri(err.to_string()))?;
    if server.plugin().is_some() {
        return Err(EngineError::UnsupportedPlugin);
    }

    let method = server.method();
    if !(method.is_aead() || method.is_aead_2022()) {
        return Err(EngineError::UnsupportedMethod(method.to_string()));
    }

    let method_name = canonical_method(&method.to_string())
        .ok_or_else(|| EngineError::UnsupportedMethod(method.to_string()))?;
    let host = server.addr().host();
    let port = server.addr().port();
    let name = server
        .remarks()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{host}:{port}"));

    let secret = server.export_password();
    validate_secret(&secret)?;

    let profile = Profile {
        id: uuid::Uuid::new_v4(),
        name,
        server: host,
        port,
        method: method_name.to_owned(),
        plugin: None,
    };

    Ok(ParsedProfile { profile, secret })
}

pub fn export_sip002(profile: &Profile, secret: &str) -> Result<String, EngineError> {
    let profile = profile.normalized();
    let mut server = build_server_config(&profile, secret)?;
    server.set_remarks(profile.name);
    Ok(server.to_url())
}

pub async fn start_proxy<F>(
    profile: &Profile,
    secret: &str,
    ports: LocalPorts,
    on_exit: F,
) -> Result<RunningProxy, EngineError>
where
    F: FnOnce(Option<String>) + Send + 'static,
{
    let profile = profile.normalized();
    let server_config = build_server_config(&profile, secret)?;

    let mut config = Config::new(ConfigType::Local);
    config
        .server
        .push(ServerInstanceConfig::with_server_config(server_config));

    let localhost =
        |port: u16| ServerAddr::SocketAddr(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    config.local.push(LocalInstanceConfig::with_local_config(
        LocalConfig::new_with_addr(localhost(ports.socks), ProtocolType::Socks),
    ));
    config.local.push(LocalInstanceConfig::with_local_config(
        LocalConfig::new_with_addr(localhost(ports.http), ProtocolType::Http),
    ));

    let server = shadowsocks_service::local::Server::new(config)
        .await
        .map_err(|err| {
            if err.kind() == io::ErrorKind::AddrInUse {
                EngineError::PortInUse(err.to_string())
            } else {
                EngineError::Start(err.to_string())
            }
        })?;

    let task = tokio::spawn(async move {
        let exit_message = match server.run().await {
            Ok(()) => Some("本地代理服务意外停止".to_owned()),
            Err(err) => Some(format!("本地代理服务异常退出: {err}")),
        };
        on_exit(exit_message);
    });

    info!(
        socks_port = ports.socks,
        http_port = ports.http,
        "本地代理已启动"
    );

    Ok(RunningProxy {
        socks_port: ports.socks,
        http_port: ports.http,
        task,
    })
}

pub async fn probe(proxy_http_port: u16, probe_url: &str) -> Result<ProbeOutcome, EngineError> {
    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{proxy_http_port}"))
        .map_err(|err| EngineError::Probe(format!("无法配置探测代理: {err}")))?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|err| EngineError::Probe(format!("无法创建探测客户端: {err}")))?;

    let started = Instant::now();
    let response = client
        .get(probe_url)
        .send()
        .await
        .map_err(|err| EngineError::Probe(classify_probe_error(&err)))?;
    let status = response.status();
    let latency_ms = started.elapsed().as_millis() as u64;

    if status.is_success() || status.is_redirection() {
        Ok(ProbeOutcome {
            latency_ms,
            status: status.as_u16(),
        })
    } else {
        Err(EngineError::Probe(format!(
            "探测地址返回 HTTP {}",
            status.as_u16()
        )))
    }
}

fn classify_probe_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        "请求超时".to_owned()
    } else if err.is_connect() {
        "无法连接到代理或目标地址".to_owned()
    } else if err.is_redirect() {
        "重定向被拒绝".to_owned()
    } else {
        err.to_string()
    }
}

pub fn spawn_probe(
    proxy_http_port: u16,
    probe_url: String,
    generation: u64,
    tx: mpsc::UnboundedSender<(u64, Result<ProbeOutcome, String>)>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let result = probe(proxy_http_port, &probe_url)
            .await
            .map_err(|err| err.to_string());
        let _ = tx.send((generation, result));
    })
}
