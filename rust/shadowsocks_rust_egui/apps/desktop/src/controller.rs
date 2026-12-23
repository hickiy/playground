use std::{
    sync::{Arc, mpsc},
    time::Duration,
};

use chrono::Utc;
use ss_client_core::{
    AppConfig, AppSnapshot, Autostart, Command, ConfigStore, ConnectionState, ControllerEvent,
    JournalStore, Notice, NoticeLevel, PlatformCapabilities, ProbeState, Profile, RestoreJournal,
    SecretStore, Settings, SystemProxy, SystemProxyConfig, SystemProxyMode, validate_profile,
    validate_secret, validate_settings,
};
use ss_client_engine::{self, LocalPorts, ProbeOutcome, RunningPacServer, RunningProxy};
use tokio::{sync::mpsc as tokio_mpsc, task::JoinHandle};
use tracing::{error, info, warn};
use uuid::Uuid;

pub struct ControllerParams {
    pub config_store: Arc<dyn ConfigStore>,
    pub journal_store: Arc<dyn JournalStore>,
    pub secrets: Arc<dyn SecretStore>,
    pub system_proxy: Arc<dyn SystemProxy>,
    pub autostart: Arc<dyn Autostart>,
    pub capabilities: PlatformCapabilities,
    pub config_path: String,
    pub log_dir: String,
}

pub struct ControllerClient {
    cmd_tx: tokio_mpsc::UnboundedSender<Command>,
    event_rx: mpsc::Receiver<ControllerEvent>,
}

impl ControllerClient {
    pub fn spawn(
        params: ControllerParams,
        runtime: &tokio::runtime::Handle,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = tokio_mpsc::unbounded_channel();
        let actor = Actor::new(params, internal_tx, internal_rx, event_tx, wake);
        runtime.spawn(actor.run(cmd_rx));
        Self { cmd_tx, event_rx }
    }

    pub fn send(&self, command: Command) -> Result<(), String> {
        self.cmd_tx
            .send(command)
            .map_err(|_| "后台控制器已停止".to_owned())
    }

    pub fn try_recv(&self) -> Option<ControllerEvent> {
        self.event_rx.try_recv().ok()
    }

    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<ControllerEvent, mpsc::RecvTimeoutError> {
        self.event_rx.recv_timeout(timeout)
    }
}

enum InternalEvent {
    EngineExited {
        session_id: u64,
        message: Option<String>,
    },
    ProbeFinished {
        generation: u64,
        result: Result<ProbeOutcome, String>,
    },
}

struct Session {
    id: u64,
    profile_id: Uuid,
    proxy: RunningProxy,
    pac_server: Option<RunningPacServer>,
    journal: Option<RestoreJournal>,
    probe_task: Option<JoinHandle<()>>,
}

struct Actor {
    params: ControllerParams,
    config: AppConfig,
    secret_configured: Vec<Uuid>,
    selected_profile: Option<Uuid>,
    launch_at_login: bool,
    state: ConnectionState,
    probe: ProbeState,
    system_proxy_warning: Option<String>,
    notice: Option<Notice>,
    pending_journal: Option<RestoreJournal>,
    session: Option<Session>,
    next_session_id: u64,
    probe_generation: u64,
    internal_tx: tokio_mpsc::UnboundedSender<InternalEvent>,
    internal_rx: tokio_mpsc::UnboundedReceiver<InternalEvent>,
    event_tx: mpsc::Sender<ControllerEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Actor {
    fn new(
        params: ControllerParams,
        internal_tx: tokio_mpsc::UnboundedSender<InternalEvent>,
        internal_rx: tokio_mpsc::UnboundedReceiver<InternalEvent>,
        event_tx: mpsc::Sender<ControllerEvent>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let mut notice = None;

        let mut config = match params.config_store.load() {
            Ok(config) => config,
            Err(err) => {
                let backup = backup_corrupt_config(&params.config_path);
                let message = match backup {
                    Some(path) => {
                        format!("加载配置失败: {err}。已使用默认配置，原文件已备份到 {path}")
                    }
                    None => format!("加载配置失败: {err}。已使用默认配置"),
                };
                error!("{message}");
                notice = Some(Notice::new(NoticeLevel::Error, message));
                AppConfig::default()
            }
        };
        config.settings = config.settings.normalized();

        let selected_profile = config
            .settings
            .last_selected_profile
            .filter(|id| config.profiles.iter().any(|profile| profile.id == *id))
            .or_else(|| config.profiles.first().map(|profile| profile.id));
        config.settings.last_selected_profile = selected_profile;

        let mut secret_configured = Vec::new();
        for profile in &config.profiles {
            match params.secrets.get(profile.id) {
                Ok(Some(_)) => secret_configured.push(profile.id),
                Ok(None) => {}
                Err(err) => {
                    let message = format!("读取节点“{}”的凭据失败: {err}", profile.name);
                    warn!("{message}");
                    if notice.is_none() {
                        notice = Some(Notice::new(NoticeLevel::Warning, message));
                    }
                }
            }
        }

        let launch_at_login = match params.autostart.is_enabled() {
            Ok(enabled) => enabled,
            Err(err) => {
                let message = format!("读取开机启动状态失败: {err}");
                warn!("{message}");
                if notice.is_none() {
                    notice = Some(Notice::new(NoticeLevel::Warning, message));
                }
                config.settings.launch_at_login
            }
        };
        config.settings.launch_at_login = launch_at_login;

        let mut pending_journal = None;
        let mut system_proxy_warning = None;
        match params.journal_store.load() {
            Ok(Some(journal)) => pending_journal = Some(journal),
            Ok(None) => {}
            Err(err) => {
                let message = format!("读取系统代理恢复日志失败: {err}");
                warn!("{message}");
                system_proxy_warning = Some(message.clone());
                if notice.is_none() {
                    notice = Some(Notice::new(NoticeLevel::Warning, message));
                }
            }
        }

        let mut actor = Self {
            params,
            config,
            secret_configured,
            selected_profile,
            launch_at_login,
            state: ConnectionState::Disconnected,
            probe: ProbeState::Idle,
            system_proxy_warning,
            notice,
            pending_journal,
            session: None,
            next_session_id: 1,
            probe_generation: 0,
            internal_tx,
            internal_rx,
            event_tx,
            wake,
        };

        if actor.pending_journal.is_some() {
            actor.recover_pending_journal();
        }

        actor
    }

    fn snapshot(&self) -> AppSnapshot {
        AppSnapshot {
            profiles: self.config.profiles.clone(),
            secret_configured: self.secret_configured.clone(),
            settings: self.config.settings.clone(),
            selected_profile: self.selected_profile,
            launch_at_login: self.launch_at_login,
            connection: self.state.clone(),
            probe: self.probe.clone(),
            system_proxy_warning: self.system_proxy_warning.clone(),
            proxy_recovery_pending: self.pending_journal.is_some(),
            notice: self.notice.clone(),
            platform: self.params.capabilities.clone(),
            config_path: self.params.config_path.clone(),
            log_dir: self.params.log_dir.clone(),
        }
    }

    fn send_event(&self, event: ControllerEvent) {
        if self.event_tx.send(event).is_ok() {
            (self.wake)();
        }
    }

    fn emit_snapshot(&self) {
        self.send_event(ControllerEvent::Snapshot(Box::new(self.snapshot())));
    }

    fn set_notice(&mut self, level: NoticeLevel, message: impl Into<String>) {
        let message = message.into();
        match level {
            NoticeLevel::Error => error!("{message}"),
            NoticeLevel::Warning => warn!("{message}"),
            NoticeLevel::Info | NoticeLevel::Success => info!("{message}"),
        }
        self.notice = Some(Notice::new(level, message));
    }

    async fn run(mut self, mut cmd_rx: tokio_mpsc::UnboundedReceiver<Command>) {
        self.emit_snapshot();
        loop {
            tokio::select! {
                maybe_command = cmd_rx.recv() => {
                    match maybe_command {
                        Some(Command::Shutdown) => {
                            if self.shutdown().await {
                                self.send_event(ControllerEvent::Exit);
                                break;
                            }
                        }
                        Some(command) => self.handle_command(command).await,
                        None => {
                            let _ = self.shutdown().await;
                            break;
                        }
                    }
                }
                maybe_internal = self.internal_rx.recv() => {
                    if let Some(event) = maybe_internal {
                        self.handle_internal(event).await;
                    }
                }
            }
        }
    }

    async fn handle_internal(&mut self, event: InternalEvent) {
        match event {
            InternalEvent::EngineExited {
                session_id,
                message,
            } => {
                if self.session.as_ref().map(|session| session.id) == Some(session_id) {
                    self.handle_engine_exited(message).await;
                }
            }
            InternalEvent::ProbeFinished { generation, result } => {
                if generation != self.probe_generation || !self.state.is_connected() {
                    return;
                }
                let checked_at = Utc::now();
                match result {
                    Ok(outcome) => {
                        self.probe = ProbeState::Success {
                            latency_ms: outcome.latency_ms,
                            status: outcome.status,
                            checked_at,
                        };
                    }
                    Err(message) => {
                        self.probe = ProbeState::Failed {
                            message,
                            checked_at,
                        };
                    }
                }
                self.emit_snapshot();
            }
        }
    }

    async fn handle_command(&mut self, command: Command) {
        match command {
            Command::SaveProfile { profile, secret } => self.handle_save_profile(profile, secret),
            Command::DeleteProfile { id } => self.handle_delete_profile(id),
            Command::SelectProfile { id } => self.handle_select_profile(id),
            Command::ImportSip002 { uri } => self.handle_import_sip002(&uri),
            Command::ExportSip002 { id } => self.handle_export_sip002(id),
            Command::Connect { id } => self.connect(id).await,
            Command::Disconnect => {
                if matches!(self.state, ConnectionState::Disconnected) {
                    return;
                }
                self.disconnect(true).await;
            }
            Command::Probe => self.handle_probe(),
            Command::UpdateSettings { settings } => self.handle_update_settings(settings),
            Command::RetryProxyRecovery => self.handle_retry_proxy_recovery(),
            Command::Shutdown => {}
        }
    }

    fn handle_save_profile(&mut self, profile: Profile, secret: Option<String>) {
        let profile = profile.normalized();
        if let Err(err) = validate_profile(&profile) {
            self.set_notice(NoticeLevel::Error, format!("保存失败: {err}"));
            self.emit_snapshot();
            return;
        }
        if self.state.active_profile() == Some(profile.id) {
            self.set_notice(NoticeLevel::Warning, "请先断开连接再修改当前节点");
            self.emit_snapshot();
            return;
        }

        let existing_index = self
            .config
            .profiles
            .iter()
            .position(|item| item.id == profile.id);
        let old_secret = if existing_index.is_some() {
            match self.params.secrets.get(profile.id) {
                Ok(secret) => secret,
                Err(err) => {
                    self.set_notice(NoticeLevel::Error, format!("读取原有密码失败: {err}"));
                    self.emit_snapshot();
                    return;
                }
            }
        } else {
            None
        };

        let new_secret = secret.filter(|secret| !secret.is_empty());
        let effective_secret = match &new_secret {
            Some(secret) => secret.clone(),
            None => match &old_secret {
                Some(secret) => secret.clone(),
                None => {
                    self.set_notice(NoticeLevel::Error, "请输入节点密码");
                    self.emit_snapshot();
                    return;
                }
            },
        };

        if let Err(err) = validate_secret(&effective_secret) {
            self.set_notice(NoticeLevel::Error, format!("保存失败: {err}"));
            self.emit_snapshot();
            return;
        }
        if let Err(err) =
            ss_client_engine::validate_profile_credentials(&profile, &effective_secret)
        {
            self.set_notice(NoticeLevel::Error, format!("保存失败: {err}"));
            self.emit_snapshot();
            return;
        }

        if new_secret.is_some()
            && let Err(err) = self.params.secrets.set(profile.id, &effective_secret)
        {
            self.set_notice(NoticeLevel::Error, format!("保存密码失败: {err}"));
            self.emit_snapshot();
            return;
        }

        let mut new_config = self.config.clone();
        if let Some(index) = existing_index {
            new_config.profiles[index] = profile.clone();
        } else {
            new_config.profiles.push(profile.clone());
        }
        if self.selected_profile.is_none() {
            self.selected_profile = Some(profile.id);
        }
        new_config.settings.last_selected_profile = self.selected_profile;

        if let Err(err) = self.params.config_store.save(&new_config) {
            self.rollback_secret(profile.id, &old_secret);
            self.set_notice(NoticeLevel::Error, format!("保存配置失败: {err}"));
            self.emit_snapshot();
            return;
        }

        self.config = new_config;
        if !self.secret_configured.contains(&profile.id) {
            self.secret_configured.push(profile.id);
        }
        self.set_notice(NoticeLevel::Success, "节点已保存");
        self.emit_snapshot();
    }

    fn rollback_secret(&self, profile_id: Uuid, old_secret: &Option<String>) {
        let result = match old_secret {
            Some(secret) => self.params.secrets.set(profile_id, secret),
            None => self.params.secrets.delete(profile_id),
        };
        if let Err(err) = result {
            warn!("回滚节点凭据失败: {err}");
        }
    }

    fn handle_delete_profile(&mut self, id: Uuid) {
        if self.state.active_profile() == Some(id) {
            self.set_notice(NoticeLevel::Warning, "请先断开连接再删除当前节点");
            self.emit_snapshot();
            return;
        }
        let Some(index) = self
            .config
            .profiles
            .iter()
            .position(|profile| profile.id == id)
        else {
            self.set_notice(NoticeLevel::Warning, "要删除的节点不存在");
            self.emit_snapshot();
            return;
        };

        let mut new_config = self.config.clone();
        new_config.profiles.remove(index);
        let selected = self
            .selected_profile
            .filter(|selected| *selected != id)
            .or_else(|| new_config.profiles.first().map(|profile| profile.id));
        new_config.settings.last_selected_profile = selected;

        if let Err(err) = self.params.config_store.save(&new_config) {
            self.set_notice(NoticeLevel::Error, format!("保存配置失败: {err}"));
            self.emit_snapshot();
            return;
        }

        self.config = new_config;
        self.selected_profile = selected;
        self.secret_configured
            .retain(|configured| *configured != id);
        let delete_error = self.params.secrets.delete(id).err();
        match delete_error {
            Some(err) => {
                self.set_notice(
                    NoticeLevel::Warning,
                    format!("节点已删除，但清理系统凭据失败: {}", err.message),
                );
            }
            None => self.set_notice(NoticeLevel::Success, "节点已删除"),
        }
        self.emit_snapshot();
    }

    fn handle_select_profile(&mut self, id: Uuid) {
        if !self.config.profiles.iter().any(|profile| profile.id == id) {
            self.set_notice(NoticeLevel::Warning, "节点不存在");
            self.emit_snapshot();
            return;
        }
        if self.selected_profile == Some(id) {
            return;
        }

        let mut new_config = self.config.clone();
        new_config.settings.last_selected_profile = Some(id);
        if let Err(err) = self.params.config_store.save(&new_config) {
            self.set_notice(NoticeLevel::Error, format!("保存配置失败: {err}"));
            self.emit_snapshot();
            return;
        }
        self.config = new_config;
        self.selected_profile = Some(id);
        self.emit_snapshot();
    }

    fn handle_import_sip002(&mut self, uri: &str) {
        let parsed = match ss_client_engine::parse_sip002(uri) {
            Ok(parsed) => parsed,
            Err(err) => {
                self.set_notice(NoticeLevel::Error, format!("导入失败: {err}"));
                self.emit_snapshot();
                return;
            }
        };
        if let Err(err) = validate_profile(&parsed.profile) {
            self.set_notice(NoticeLevel::Error, format!("导入失败: {err}"));
            self.emit_snapshot();
            return;
        }
        if let Err(err) =
            ss_client_engine::validate_profile_credentials(&parsed.profile, &parsed.secret)
        {
            self.set_notice(NoticeLevel::Error, format!("导入失败: {err}"));
            self.emit_snapshot();
            return;
        }
        if let Err(err) = self.params.secrets.set(parsed.profile.id, &parsed.secret) {
            self.set_notice(NoticeLevel::Error, format!("保存导入节点的密码失败: {err}"));
            self.emit_snapshot();
            return;
        }

        let mut new_config = self.config.clone();
        new_config.profiles.push(parsed.profile.clone());
        new_config.settings.last_selected_profile = Some(parsed.profile.id);
        if let Err(err) = self.params.config_store.save(&new_config) {
            let _ = self.params.secrets.delete(parsed.profile.id);
            self.set_notice(NoticeLevel::Error, format!("保存配置失败: {err}"));
            self.emit_snapshot();
            return;
        }

        self.config = new_config;
        self.selected_profile = Some(parsed.profile.id);
        if !self.secret_configured.contains(&parsed.profile.id) {
            self.secret_configured.push(parsed.profile.id);
        }
        self.set_notice(
            NoticeLevel::Success,
            format!("已导入节点: {}", parsed.profile.name),
        );
        self.emit_snapshot();
    }

    fn handle_export_sip002(&mut self, id: Uuid) {
        let Some(profile) = self
            .config
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
        else {
            self.set_notice(NoticeLevel::Warning, "节点不存在");
            self.emit_snapshot();
            return;
        };
        let secret = match self.params.secrets.get(id) {
            Ok(Some(secret)) => secret,
            Ok(None) => {
                self.set_notice(NoticeLevel::Error, "该节点尚未保存密码，无法导出");
                self.emit_snapshot();
                return;
            }
            Err(err) => {
                self.set_notice(NoticeLevel::Error, format!("读取密码失败: {err}"));
                self.emit_snapshot();
                return;
            }
        };

        match ss_client_engine::export_sip002(&profile, &secret) {
            Ok(uri) => {
                self.set_notice(NoticeLevel::Success, "SIP002 已复制到剪贴板（包含密码）");
                self.emit_snapshot();
                self.send_event(ControllerEvent::CopyText(uri));
            }
            Err(err) => {
                self.set_notice(NoticeLevel::Error, format!("导出失败: {err}"));
                self.emit_snapshot();
            }
        }
    }

    async fn connect(&mut self, profile_id: Uuid) {
        if !matches!(self.state, ConnectionState::Disconnected) {
            self.set_notice(
                NoticeLevel::Warning,
                "当前状态无法连接，请先断开或等待操作完成",
            );
            self.emit_snapshot();
            return;
        }
        if self.pending_journal.is_some() {
            self.set_notice(
                NoticeLevel::Error,
                "上次系统代理恢复尚未完成，请先点击“恢复系统代理”",
            );
            self.emit_snapshot();
            return;
        }

        let Some(profile) = self
            .config
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            self.set_notice(NoticeLevel::Error, "要连接的节点不存在");
            self.emit_snapshot();
            return;
        };
        let settings = self.config.settings.clone();
        if let Err(err) = validate_settings(&settings) {
            self.set_notice(NoticeLevel::Error, format!("设置无效: {err}"));
            self.emit_snapshot();
            return;
        }

        let secret = match self.params.secrets.get(profile_id) {
            Ok(Some(secret)) => secret,
            Ok(None) => {
                self.set_notice(NoticeLevel::Error, "该节点尚未保存密码，请编辑节点后重试");
                self.emit_snapshot();
                return;
            }
            Err(err) => {
                self.set_notice(NoticeLevel::Error, format!("读取节点密码失败: {err}"));
                self.emit_snapshot();
                return;
            }
        };
        if let Err(err) = ss_client_engine::validate_profile_credentials(&profile, &secret) {
            self.set_notice(NoticeLevel::Error, format!("节点配置无效: {err}"));
            self.emit_snapshot();
            return;
        }

        let ports = LocalPorts {
            socks: settings.local_socks_port,
            http: settings.local_http_port,
        };
        self.state = ConnectionState::Connecting { profile_id };
        self.probe = ProbeState::Idle;
        self.notice = None;
        self.emit_snapshot();

        let session_id = self.next_session_id;
        self.next_session_id += 1;
        let internal_tx = self.internal_tx.clone();
        let proxy = match ss_client_engine::start_proxy(&profile, &secret, ports, move |message| {
            let _ = internal_tx.send(InternalEvent::EngineExited {
                session_id,
                message,
            });
        })
        .await
        {
            Ok(proxy) => proxy,
            Err(err) => {
                self.state = ConnectionState::Disconnected;
                self.set_notice(NoticeLevel::Error, format!("连接失败: {err}"));
                self.emit_snapshot();
                return;
            }
        };

        let mut pac_server: Option<RunningPacServer> = None;
        let mut journal_opt = None;
        if settings.auto_system_proxy {
            if self.params.capabilities.system_proxy {
                let mode = settings.system_proxy_mode;
                let pac_url = if mode == SystemProxyMode::Pac {
                    let script = ss_client_engine::generate_pac_script(
                        ports.http,
                        &settings.effective_pac_whitelist(),
                    );
                    let server = match ss_client_engine::start_pac_server(script).await {
                        Ok(server) => server,
                        Err(err) => {
                            self.fail_connect(proxy, None, format!("无法启动本地 PAC 服务: {err}"))
                                .await;
                            return;
                        }
                    };
                    let url = server.url();
                    pac_server = Some(server);
                    Some(url)
                } else {
                    None
                };
                let proxy_config = SystemProxyConfig {
                    mode,
                    http_port: ports.http,
                    bypass: settings.bypass_list.clone(),
                    pac_url,
                };
                let original = match self.params.system_proxy.snapshot() {
                    Ok(snapshot) => snapshot,
                    Err(err) => {
                        self.fail_connect(
                            proxy,
                            pac_server,
                            format!("读取系统代理设置失败: {err}"),
                        )
                        .await;
                        return;
                    }
                };
                let expected = match self.params.system_proxy.expected_applied(&proxy_config) {
                    Ok(snapshot) => snapshot,
                    Err(err) => {
                        self.fail_connect(proxy, pac_server, format!("无法设置系统代理: {err}"))
                            .await;
                        return;
                    }
                };
                let journal = RestoreJournal::new(original.clone(), expected);
                if let Err(err) = self.params.journal_store.save(&journal) {
                    self.fail_connect(
                        proxy,
                        pac_server,
                        format!("写入系统代理恢复日志失败: {err}"),
                    )
                    .await;
                    return;
                }

                if let Err(err) = self.params.system_proxy.apply(&proxy_config) {
                    match self.params.system_proxy.restore(&original) {
                        Ok(()) => {
                            let _ = self.params.journal_store.clear();
                        }
                        Err(restore_err) => {
                            self.pending_journal = Some(journal);
                            self.system_proxy_warning =
                                Some(format!("应用系统代理失败且恢复原设置失败: {restore_err}"));
                        }
                    }
                    self.fail_connect(proxy, pac_server, format!("应用系统代理失败: {err}"))
                        .await;
                    return;
                }
                journal_opt = Some(journal);
            } else {
                self.set_notice(
                    NoticeLevel::Warning,
                    "当前平台不支持系统代理，仅启动本地代理",
                );
            }
        }

        let system_proxy_applied = journal_opt.is_some();
        self.session = Some(Session {
            id: session_id,
            profile_id,
            proxy,
            pac_server,
            journal: journal_opt,
            probe_task: None,
        });
        self.state = ConnectionState::Connected {
            profile_id,
            socks_port: ports.socks,
            http_port: ports.http,
            system_proxy_applied,
        };
        if system_proxy_applied {
            self.system_proxy_warning = None;
        }
        self.emit_snapshot();
        self.start_probe();
    }

    async fn fail_connect(
        &mut self,
        proxy: RunningProxy,
        pac_server: Option<RunningPacServer>,
        message: String,
    ) {
        if let Some(server) = pac_server {
            server.stop().await;
        }
        proxy.stop().await;
        self.state = ConnectionState::Disconnected;
        self.probe = ProbeState::Idle;
        self.set_notice(NoticeLevel::Error, message);
        self.emit_snapshot();
    }

    fn abort_probe(&mut self) {
        self.probe_generation += 1;
        if let Some(session) = self.session.as_mut()
            && let Some(task) = session.probe_task.take()
        {
            task.abort();
        }
        self.probe = ProbeState::Idle;
    }

    fn start_probe(&mut self) {
        let ConnectionState::Connected { http_port, .. } = self.state.clone() else {
            return;
        };
        if self.session.is_none() {
            return;
        }
        self.abort_probe();
        let generation = self.probe_generation;
        self.probe = ProbeState::Testing {
            started_at: Utc::now(),
        };
        let probe_url = self.config.settings.probe_url.clone();
        let internal_tx = self.internal_tx.clone();
        let task = tokio::spawn(async move {
            let result = ss_client_engine::probe(http_port, &probe_url)
                .await
                .map_err(|err| err.to_string());
            let _ = internal_tx.send(InternalEvent::ProbeFinished { generation, result });
        });
        if let Some(session) = self.session.as_mut() {
            session.probe_task = Some(task);
        }
        self.emit_snapshot();
    }

    fn handle_probe(&mut self) {
        if !self.state.is_connected() {
            self.set_notice(NoticeLevel::Warning, "请先连接节点再进行延迟测试");
            self.emit_snapshot();
            return;
        }
        if self.probe.is_testing() {
            return;
        }
        self.start_probe();
    }

    async fn disconnect(&mut self, emit_progress: bool) -> bool {
        if matches!(self.state, ConnectionState::Disconnected) {
            return true;
        }
        let Some(session) = self.session.as_ref() else {
            self.state = ConnectionState::Disconnected;
            self.probe = ProbeState::Idle;
            self.emit_snapshot();
            return true;
        };
        let profile_id = session.profile_id;
        let ports = session.proxy.ports();
        let journal_opt = session.journal.clone();

        self.abort_probe();
        if emit_progress {
            self.state = ConnectionState::Disconnecting { profile_id };
            self.emit_snapshot();
        }

        let mut external_warning = None;
        let mut clear_warning = None;

        if let Some(journal) = journal_opt {
            match self.params.system_proxy.current_matches(&journal.applied) {
                Ok(true) => {
                    match self.params.system_proxy.restore(&journal.original) {
                        Ok(()) => {
                            if let Err(err) = self.params.journal_store.clear() {
                                clear_warning = Some(format!("清理系统代理恢复日志失败: {err}"));
                            }
                            if let Some(session) = self.session.as_mut() {
                                session.journal = None;
                            }
                        }
                        Err(err) => {
                            self.state = ConnectionState::Connected {
                                profile_id,
                                socks_port: ports.socks,
                                http_port: ports.http,
                                system_proxy_applied: true,
                            };
                            self.system_proxy_warning = Some(format!("系统代理恢复失败: {err}"));
                            self.set_notice(
                            NoticeLevel::Error,
                            format!("断开失败：系统代理恢复失败: {err}。本地代理保持运行，可重试断开"),
                        );
                            self.emit_snapshot();
                            return false;
                        }
                    }
                }
                Ok(false) => {
                    let _ = self.params.journal_store.clear();
                    if let Some(session) = self.session.as_mut() {
                        session.journal = None;
                    }
                    external_warning =
                        Some("检测到系统代理已被外部修改，未覆盖当前设置".to_owned());
                }
                Err(err) => {
                    self.state = ConnectionState::Connected {
                        profile_id,
                        socks_port: ports.socks,
                        http_port: ports.http,
                        system_proxy_applied: true,
                    };
                    self.system_proxy_warning = Some(format!("读取系统代理状态失败: {err}"));
                    self.set_notice(
                        NoticeLevel::Error,
                        format!("断开失败：读取系统代理状态失败: {err}。本地代理保持运行"),
                    );
                    self.emit_snapshot();
                    return false;
                }
            }
        }

        if let Some(session) = self.session.take() {
            if let Some(task) = session.probe_task {
                task.abort();
            }
            if let Some(server) = session.pac_server {
                server.stop().await;
            }
            session.proxy.stop().await;
        }
        self.state = ConnectionState::Disconnected;
        self.probe = ProbeState::Idle;
        self.probe_generation += 1;

        if let Some(message) = external_warning {
            self.system_proxy_warning = Some(message.clone());
            self.set_notice(NoticeLevel::Warning, message);
        } else if let Some(message) = clear_warning {
            self.system_proxy_warning = Some(message.clone());
            self.set_notice(NoticeLevel::Warning, message);
        } else {
            self.system_proxy_warning = None;
            self.set_notice(NoticeLevel::Success, "已断开连接");
        }
        self.emit_snapshot();
        true
    }

    async fn handle_engine_exited(&mut self, message: Option<String>) {
        let Some(session) = self.session.take() else {
            return;
        };
        let Session {
            id: _,
            profile_id: _,
            proxy,
            pac_server,
            journal,
            probe_task,
        } = session;
        if let Some(task) = probe_task {
            task.abort();
        }
        self.probe_generation += 1;

        let reason = message.unwrap_or_else(|| "本地代理服务意外停止".to_owned());
        let mut notice = Notice::new(NoticeLevel::Error, reason.clone());
        if let Some(journal) = journal {
            match self.params.system_proxy.current_matches(&journal.applied) {
                Ok(true) => match self.params.system_proxy.restore(&journal.original) {
                    Ok(()) => {
                        let _ = self.params.journal_store.clear();
                        self.system_proxy_warning = None;
                    }
                    Err(err) => {
                        self.pending_journal = Some(journal);
                        self.system_proxy_warning = Some(format!("系统代理恢复失败: {err}"));
                        notice = Notice::new(
                            NoticeLevel::Error,
                            format!(
                                "{reason}；并且系统代理恢复失败: {err}。请点击“恢复系统代理”重试"
                            ),
                        );
                    }
                },
                Ok(false) => {
                    let _ = self.params.journal_store.clear();
                    let warning = "检测到系统代理已被外部修改，未覆盖当前设置".to_owned();
                    self.system_proxy_warning = Some(warning.clone());
                    notice = Notice::new(NoticeLevel::Warning, format!("{reason}；{warning}"));
                }
                Err(err) => {
                    self.pending_journal = Some(journal);
                    self.system_proxy_warning = Some(format!("读取系统代理状态失败: {err}"));
                    notice = Notice::new(
                        NoticeLevel::Error,
                        format!(
                            "{reason}；并且无法确认系统代理状态: {err}。请点击“恢复系统代理”重试"
                        ),
                    );
                }
            }
        }

        if let Some(server) = pac_server {
            server.stop().await;
        }
        let _ = proxy.stop().await;
        self.state = ConnectionState::Disconnected;
        self.probe = ProbeState::Idle;
        self.notice = Some(notice);
        self.emit_snapshot();
    }

    fn handle_update_settings(&mut self, settings: Settings) {
        let mut settings = settings.normalized();
        if let Err(err) = validate_settings(&settings) {
            self.set_notice(NoticeLevel::Error, format!("设置无效: {err}"));
            self.emit_snapshot();
            return;
        }

        let old_launch = self.launch_at_login;
        let requested_launch = settings.launch_at_login;
        let mut autostart_error = None;
        if requested_launch != old_launch {
            if self.params.capabilities.autostart {
                match self.params.autostart.set_enabled(requested_launch) {
                    Ok(()) => self.launch_at_login = requested_launch,
                    Err(err) => {
                        settings.launch_at_login = old_launch;
                        autostart_error = Some(format!("设置开机启动失败: {err}"));
                    }
                }
            } else {
                settings.launch_at_login = false;
                autostart_error = Some("当前平台不支持开机启动".to_owned());
            }
        } else {
            settings.launch_at_login = old_launch;
        }

        let connection_settings_changed = settings.local_socks_port
            != self.config.settings.local_socks_port
            || settings.local_http_port != self.config.settings.local_http_port
            || settings.auto_system_proxy != self.config.settings.auto_system_proxy
            || settings.system_proxy_mode != self.config.settings.system_proxy_mode
            || settings.pac_whitelist != self.config.settings.pac_whitelist
            || settings.probe_url != self.config.settings.probe_url
            || settings.bypass_list != self.config.settings.bypass_list;
        let mut new_config = self.config.clone();
        new_config.settings = settings;
        new_config.settings.last_selected_profile = self.selected_profile;

        if let Err(err) = self.params.config_store.save(&new_config) {
            if self.launch_at_login != old_launch {
                let _ = self.params.autostart.set_enabled(old_launch);
                self.launch_at_login = old_launch;
            }
            self.set_notice(NoticeLevel::Error, format!("保存设置失败: {err}"));
            self.emit_snapshot();
            return;
        }

        self.config = new_config;
        if let Some(message) = autostart_error {
            self.set_notice(NoticeLevel::Warning, format!("{message}（其余设置已保存）"));
        } else if self.state.is_connected() && connection_settings_changed {
            self.set_notice(
                NoticeLevel::Success,
                "设置已保存；本地代理与系统代理相关修改将在下次连接时生效",
            );
        } else {
            self.set_notice(NoticeLevel::Success, "设置已保存");
        }
        self.emit_snapshot();
    }

    fn recover_pending_journal(&mut self) -> bool {
        let Some(journal) = self.pending_journal.clone() else {
            return true;
        };

        match self.params.system_proxy.current_matches(&journal.applied) {
            Ok(true) => match self.params.system_proxy.restore(&journal.original) {
                Ok(()) => {
                    let clear_error = self.params.journal_store.clear().err();
                    self.pending_journal = None;
                    self.system_proxy_warning = None;
                    match clear_error {
                        Some(err) => {
                            let message = format!("系统代理已恢复，但清理恢复日志失败: {err}");
                            self.system_proxy_warning = Some(message.clone());
                            self.set_notice(NoticeLevel::Warning, message);
                        }
                        None => {
                            self.set_notice(
                                NoticeLevel::Success,
                                "已恢复上次异常退出前的系统代理设置",
                            );
                        }
                    }
                    true
                }
                Err(err) => {
                    let message = format!("系统代理恢复失败: {err}");
                    self.system_proxy_warning = Some(message.clone());
                    self.set_notice(
                        NoticeLevel::Error,
                        format!("{message}。请检查系统设置后重试"),
                    );
                    false
                }
            },
            Ok(false) => {
                let _ = self.params.journal_store.clear();
                self.pending_journal = None;
                let message = "检测到系统代理已被外部修改，未覆盖当前设置".to_owned();
                self.system_proxy_warning = Some(message.clone());
                self.set_notice(NoticeLevel::Warning, message);
                true
            }
            Err(err) => {
                let message = format!("读取系统代理状态失败: {err}");
                self.system_proxy_warning = Some(message.clone());
                self.set_notice(NoticeLevel::Error, format!("{message}。请重试"));
                false
            }
        }
    }

    fn handle_retry_proxy_recovery(&mut self) {
        if self.pending_journal.is_none() {
            self.set_notice(NoticeLevel::Info, "没有待恢复的系统代理设置");
            self.emit_snapshot();
            return;
        }
        self.recover_pending_journal();
        self.emit_snapshot();
    }

    async fn shutdown(&mut self) -> bool {
        if self.pending_journal.is_some() && !self.recover_pending_journal() {
            self.emit_snapshot();
            return false;
        }
        if matches!(self.state, ConnectionState::Connected { .. }) && !self.disconnect(true).await {
            return false;
        }
        if let Some(session) = self.session.take() {
            if let Some(task) = session.probe_task {
                task.abort();
            }
            if let Some(server) = session.pac_server {
                server.stop().await;
            }
            session.proxy.stop().await;
        }
        self.state = ConnectionState::Disconnected;
        true
    }
}

fn backup_corrupt_config(config_path: &str) -> Option<String> {
    if config_path.is_empty() {
        return None;
    }
    let path = std::path::Path::new(config_path);
    if !path.exists() {
        return None;
    }
    let backup = format!("{config_path}.bak");
    match std::fs::copy(path, &backup) {
        Ok(_) => Some(backup),
        Err(err) => {
            warn!("备份损坏的配置文件失败: {err}");
            None
        }
    }
}
