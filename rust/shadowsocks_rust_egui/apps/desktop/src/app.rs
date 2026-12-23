use std::{path::Path, sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use eframe::egui::{
    self, Align, Align2, Color32, FontData, FontFamily, FontInsert, FontPriority, InsertFontFamily,
    Layout, RichText, TextEdit, Vec2,
};
use ss_client_core::{
    AppSnapshot, Command, ConnectionState, ControllerEvent, NoticeLevel, PlatformCapabilities,
    ProbeState, Profile, SUPPORTED_METHODS, Settings, SystemProxyMode, format_bypass_list,
    parse_bypass_list, probe_host, validate_profile, validate_secret, validate_settings,
};
use ss_client_platform::single_instance::SingleInstance;
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    controller::{ControllerClient, ControllerParams},
    icon::egui_icon,
    logging::{open_directory, read_recent_logs},
    tray::{TrayAction, TrayManager},
};

const BUNDLED_CJK_FONT: &[u8] = include_bytes!("../../../assets/NotoSansSC-VF.ttf");
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const RED: Color32 = Color32::from_rgb(248, 113, 113);
const GREEN: Color32 = Color32::from_rgb(74, 222, 128);
const YELLOW: Color32 = Color32::from_rgb(250, 204, 21);
const BLUE: Color32 = Color32::from_rgb(96, 165, 250);
const MUTED: Color32 = Color32::from_rgb(148, 163, 184);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Profiles,
    Settings,
    Logs,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogFilter {
    All,
    Info,
    Warn,
    Error,
}

impl LogFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }

    fn matches(self, line: &str) -> bool {
        match self {
            Self::All => true,
            Self::Info => line.contains(" INFO"),
            Self::Warn => line.contains(" WARN"),
            Self::Error => line.contains(" ERROR"),
        }
    }
}

#[derive(Clone)]
struct ProfileEditor {
    id: Uuid,
    is_new: bool,
    name: String,
    server: String,
    port: String,
    method: String,
    secret: String,
    has_existing_secret: bool,
    error: Option<String>,
}

impl ProfileEditor {
    fn new() -> Self {
        Self {
            id: Uuid::new_v4(),
            is_new: true,
            name: String::new(),
            server: String::new(),
            port: "8095".to_owned(),
            method: "aes-256-gcm".to_owned(),
            secret: String::new(),
            has_existing_secret: false,
            error: None,
        }
    }

    fn from_profile(profile: &Profile, has_existing_secret: bool) -> Self {
        Self {
            id: profile.id,
            is_new: false,
            name: profile.name.clone(),
            server: profile.server.clone(),
            port: profile.port.to_string(),
            method: profile.method.clone(),
            secret: String::new(),
            has_existing_secret,
            error: None,
        }
    }
}

#[derive(Clone)]
struct SettingsUi {
    local_socks_port: String,
    local_http_port: String,
    auto_system_proxy: bool,
    system_proxy_mode: SystemProxyMode,
    pac_whitelist_text: String,
    bypass_text: String,
    probe_url: String,
    start_minimized: bool,
    launch_at_login: bool,
    close_to_tray: bool,
}

impl SettingsUi {
    fn from_settings(settings: &Settings) -> Self {
        Self {
            local_socks_port: settings.local_socks_port.to_string(),
            local_http_port: settings.local_http_port.to_string(),
            auto_system_proxy: settings.auto_system_proxy,
            system_proxy_mode: settings.system_proxy_mode,
            pac_whitelist_text: format_bypass_list(&settings.pac_whitelist),
            bypass_text: format_bypass_list(&settings.bypass_list),
            probe_url: settings.probe_url.clone(),
            start_minimized: settings.start_minimized,
            launch_at_login: settings.launch_at_login,
            close_to_tray: settings.close_to_tray,
        }
    }

    fn to_settings(&self, selected_profile: Option<Uuid>) -> Result<Settings, String> {
        let local_socks_port = parse_port(&self.local_socks_port, "SOCKS5 端口")?;
        let local_http_port = parse_port(&self.local_http_port, "HTTP 端口")?;
        let settings = Settings {
            local_socks_port,
            local_http_port,
            auto_system_proxy: self.auto_system_proxy,
            system_proxy_mode: self.system_proxy_mode,
            pac_whitelist: parse_bypass_list(&self.pac_whitelist_text),
            bypass_list: parse_bypass_list(&self.bypass_text),
            probe_url: self.probe_url.trim().to_owned(),
            start_minimized: self.start_minimized,
            launch_at_login: self.launch_at_login,
            close_to_tray: self.close_to_tray,
            last_selected_profile: selected_profile,
        };
        validate_settings(&settings).map_err(|err| err.to_string())?;
        Ok(settings)
    }
}

fn parse_port(text: &str, label: &str) -> Result<u16, String> {
    let port: u16 = text
        .trim()
        .parse()
        .map_err(|_| format!("{label}不是有效端口"))?;
    if port == 0 {
        return Err(format!("{label}必须在 1-65535 之间"));
    }
    Ok(port)
}

pub struct DesktopApp {
    controller: ControllerClient,
    snapshot: Option<AppSnapshot>,
    page: Page,
    editor: Option<ProfileEditor>,
    import_open: bool,
    import_uri: String,
    import_error: Option<String>,
    confirm_delete: Option<Uuid>,
    settings_draft: SettingsUi,
    settings_dirty: bool,
    settings_error: Option<String>,
    log_filter: LogFilter,
    log_lines: Vec<String>,
    dismissed_notice_at: Option<DateTime<Utc>>,
    dismissed_warning: Option<String>,
    tray: Option<TrayManager>,
    single_instance: Option<SingleInstance>,
    allow_close: bool,
    exit_requested: bool,
    initial_minimize_done: bool,
}

impl DesktopApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        controller: ControllerClient,
        single_instance: Option<SingleInstance>,
    ) -> Self {
        install_fonts(&cc.egui_ctx);
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        install_text_styles(&cc.egui_ctx);

        let tray = match TrayManager::new() {
            Ok(tray) => Some(tray),
            Err(err) => {
                warn!("初始化系统托盘失败: {err}");
                None
            }
        };

        Self {
            controller,
            snapshot: None,
            page: Page::Profiles,
            editor: None,
            import_open: false,
            import_uri: String::new(),
            import_error: None,
            confirm_delete: None,
            settings_draft: SettingsUi::from_settings(&Settings::default()),
            settings_dirty: false,
            settings_error: None,
            log_filter: LogFilter::All,
            log_lines: Vec::new(),
            dismissed_notice_at: None,
            dismissed_warning: None,
            tray,
            single_instance,
            allow_close: false,
            exit_requested: false,
            initial_minimize_done: false,
        }
    }

    fn send(&self, command: Command) {
        if let Err(err) = self.controller.send(command) {
            warn!("发送控制器命令失败: {err}");
        }
    }

    fn poll_controller(&mut self, ctx: &egui::Context) {
        while let Some(event) = self.controller.try_recv() {
            match event {
                ControllerEvent::Snapshot(snapshot) => self.apply_snapshot(*snapshot),
                ControllerEvent::CopyText(text) => ctx.copy_text(text),
                ControllerEvent::Exit => {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn apply_snapshot(&mut self, snapshot: AppSnapshot) {
        let first = self.snapshot.is_none();
        if first || !self.settings_dirty {
            self.settings_draft = SettingsUi::from_settings(&snapshot.settings);
        }
        if snapshot.system_proxy_warning.is_none() {
            self.dismissed_warning = None;
        }
        if snapshot
            .notice
            .as_ref()
            .is_some_and(|notice| notice.level == NoticeLevel::Error)
        {
            self.exit_requested = false;
        }
        if self.editor.as_ref().is_some_and(|editor| {
            !editor.is_new && !snapshot.profiles.iter().any(|p| p.id == editor.id)
        }) {
            self.editor = None;
        }
        self.snapshot = Some(snapshot);
    }

    fn show_window(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn request_shutdown(&mut self, ctx: &egui::Context) {
        if self.exit_requested {
            return;
        }
        self.exit_requested = true;
        if let Err(err) = self.controller.send(Command::Shutdown) {
            self.exit_requested = false;
            warn!("请求退出失败: {err}");
        }
        ctx.request_repaint();
    }

    fn on_connect_button(&mut self) {
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        match snapshot.connection {
            ConnectionState::Connected { .. } => self.send(Command::Disconnect),
            ConnectionState::Disconnected => {
                if let Some(id) = snapshot.selected_profile {
                    self.send(Command::Connect { id });
                }
            }
            ConnectionState::Connecting { .. } | ConnectionState::Disconnecting { .. } => {}
        }
    }

    fn toggle_connection(&mut self) {
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        match snapshot.connection {
            ConnectionState::Connected { .. } => self.send(Command::Disconnect),
            ConnectionState::Disconnected => {
                if !snapshot.proxy_recovery_pending
                    && let Some(id) = snapshot.selected_profile
                {
                    self.send(Command::Connect { id });
                }
            }
            ConnectionState::Connecting { .. } | ConnectionState::Disconnecting { .. } => {}
        }
    }

    fn switch_page(&mut self, page: Page) {
        self.page = page;
        match page {
            Page::Logs => self.reload_logs(),
            Page::Settings => {
                if !self.settings_dirty
                    && let Some(snapshot) = &self.snapshot
                {
                    self.settings_draft = SettingsUi::from_settings(&snapshot.settings);
                    self.settings_error = None;
                }
            }
            Page::Profiles => {}
        }
    }

    fn reload_logs(&mut self) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        self.log_lines = read_recent_logs(Path::new(&snapshot.log_dir), 1500);
    }

    fn open_new_editor(&mut self) {
        self.editor = Some(ProfileEditor::new());
        self.page = Page::Profiles;
    }

    fn open_edit_editor(&mut self, profile: &Profile, has_secret: bool) {
        self.editor = Some(ProfileEditor::from_profile(profile, has_secret));
        self.page = Page::Profiles;
    }

    fn save_editor(&mut self) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        let port = match parse_port(&editor.port, "服务器端口") {
            Ok(port) => port,
            Err(err) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(err);
                }
                return;
            }
        };
        let profile = Profile {
            id: editor.id,
            name: editor.name.trim().to_owned(),
            server: editor.server.trim().to_owned(),
            port,
            method: editor.method.clone(),
            plugin: None,
        };
        if let Err(err) = validate_profile(&profile) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(err.to_string());
            }
            return;
        }
        if editor.secret.is_empty() && !editor.has_existing_secret {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some("请输入节点密码".to_owned());
            }
            return;
        }
        if !editor.secret.is_empty()
            && let Err(err) = validate_secret(&editor.secret)
        {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(err.to_string());
            }
            return;
        }

        let secret = if editor.secret.is_empty() {
            None
        } else {
            Some(editor.secret.clone())
        };
        self.send(Command::SaveProfile { profile, secret });
        self.editor = None;
    }

    fn tray_status(&self, snapshot: &AppSnapshot) -> (bool, bool, String) {
        let connected = snapshot.connection.is_connected();
        let toggle_enabled = connected
            || (matches!(snapshot.connection, ConnectionState::Disconnected)
                && snapshot.selected_profile.is_some()
                && !snapshot.proxy_recovery_pending);
        let tooltip = match snapshot.active_profile() {
            Some(profile) if !matches!(snapshot.connection, ConnectionState::Disconnected) => {
                format!(
                    "SS Client - {}（{}）",
                    snapshot.connection.label(),
                    profile.name
                )
            }
            _ => format!("SS Client - {}", snapshot.connection.label()),
        };
        (connected, toggle_enabled, tooltip)
    }

    fn render_header(&mut self, ui: &mut egui::Ui) {
        let Some(snapshot) = self.snapshot.clone() else {
            ui.heading("SS Client");
            return;
        };
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.heading("SS Client");
            ui.separator();
            let status_color = match snapshot.connection {
                ConnectionState::Disconnected => MUTED,
                ConnectionState::Connecting { .. } | ConnectionState::Disconnecting { .. } => {
                    YELLOW
                }
                ConnectionState::Connected { .. } => GREEN,
            };
            ui.label(
                RichText::new(snapshot.connection.label())
                    .color(status_color)
                    .strong(),
            );
            if let Some(active) = snapshot.active_profile() {
                ui.label(RichText::new(format!("· {}", active.name)).color(MUTED));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (text, enabled, reason) = match snapshot.connection {
                    ConnectionState::Disconnected => {
                        if snapshot.proxy_recovery_pending {
                            ("连接", false, "请先恢复系统代理")
                        } else if snapshot.selected_profile.is_none() {
                            ("连接", false, "请先选择或添加节点")
                        } else {
                            ("连接", true, "")
                        }
                    }
                    ConnectionState::Connecting { .. } => ("连接中...", false, ""),
                    ConnectionState::Connected { .. } => ("断开", true, ""),
                    ConnectionState::Disconnecting { .. } => ("断开中...", false, ""),
                };
                let response = ui.add_enabled(
                    enabled,
                    egui::Button::new(text).min_size(Vec2::new(96.0, 30.0)),
                );
                if response.clicked() {
                    self.on_connect_button();
                }
                if !reason.is_empty() {
                    response.on_disabled_hover_text(reason);
                }
            });
        });
        ui.add_space(4.0);
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        let Some(snapshot) = self.snapshot.clone() else {
            ui.spinner();
            return;
        };

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("节点").strong());
            ui.label(RichText::new(format!("({})", snapshot.profiles.len())).color(MUTED));
        });
        ui.add_space(6.0);

        let mut select_id = None;
        egui::ScrollArea::vertical()
            .id_salt("profile-list")
            .max_height(360.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if snapshot.profiles.is_empty() {
                    ui.label(RichText::new("还没有节点").color(MUTED));
                }
                for profile in &snapshot.profiles {
                    let selected = snapshot.selected_profile == Some(profile.id);
                    let active = snapshot.connection.active_profile() == Some(profile.id);
                    let title = if active {
                        format!("● {}\n{}:{}", profile.name, profile.server, profile.port)
                    } else {
                        format!("{}\n{}:{}", profile.name, profile.server, profile.port)
                    };
                    let response = ui.add_sized(
                        [ui.available_width(), 46.0],
                        egui::Button::new(title).selected(selected),
                    );
                    if response.clicked() {
                        select_id = Some(profile.id);
                    }
                    response.on_hover_text(format!("加密方式: {}", profile.method));
                    ui.add_space(4.0);
                }
            });
        if let Some(id) = select_id {
            self.send(Command::SelectProfile { id });
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("添加节点").clicked() {
                self.open_new_editor();
            }
            if ui.button("导入 SIP002").clicked() {
                self.import_open = true;
                self.import_error = None;
            }
        });

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(6.0);
        if ui
            .selectable_label(self.page == Page::Profiles, "节点与连接")
            .clicked()
        {
            self.switch_page(Page::Profiles);
        }
        if ui
            .selectable_label(self.page == Page::Settings, "设置")
            .clicked()
        {
            self.switch_page(Page::Settings);
        }
        if ui
            .selectable_label(self.page == Page::Logs, "日志")
            .clicked()
        {
            self.switch_page(Page::Logs);
        }

        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("v{APP_VERSION} · 仅本地回环监听"))
                    .small()
                    .color(MUTED),
            );
        });
    }

    fn render_notice(&mut self, ui: &mut egui::Ui, snapshot: &AppSnapshot) {
        let Some(notice) = snapshot.notice.clone() else {
            return;
        };
        if self.dismissed_notice_at == Some(notice.at) {
            return;
        }
        let (fill, color) = match notice.level {
            NoticeLevel::Info => (Color32::from_rgba_unmultiplied(37, 99, 235, 45), BLUE),
            NoticeLevel::Success => (Color32::from_rgba_unmultiplied(22, 163, 74, 45), GREEN),
            NoticeLevel::Warning => (Color32::from_rgba_unmultiplied(202, 138, 4, 45), YELLOW),
            NoticeLevel::Error => (Color32::from_rgba_unmultiplied(220, 38, 38, 65), RED),
        };
        let mut dismiss = false;
        egui::Frame::NONE
            .fill(fill)
            .corner_radius(6)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&notice.message).color(color));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("×").clicked() {
                            dismiss = true;
                        }
                    });
                });
            });
        ui.add_space(8.0);
        if dismiss {
            self.dismissed_notice_at = Some(notice.at);
        }
    }

    fn render_proxy_warning(&mut self, ui: &mut egui::Ui, snapshot: &AppSnapshot) {
        let Some(warning) = snapshot.system_proxy_warning.clone() else {
            return;
        };
        if snapshot.proxy_recovery_pending && self.dismissed_warning == Some(warning.clone()) {
            self.dismissed_warning = None;
        }
        if !snapshot.proxy_recovery_pending && self.dismissed_warning == Some(warning.clone()) {
            return;
        }

        let mut dismiss = false;
        let mut retry = false;
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(217, 119, 6, 55))
            .corner_radius(6)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("系统代理: {warning}")).color(YELLOW));
                    if snapshot.proxy_recovery_pending {
                        if ui.button("恢复系统代理").clicked() {
                            retry = true;
                        }
                    } else if ui.small_button("×").clicked() {
                        dismiss = true;
                    }
                });
            });
        ui.add_space(8.0);

        if retry {
            self.send(Command::RetryProxyRecovery);
        }
        if dismiss {
            self.dismissed_warning = Some(warning);
        }
    }

    fn render_profiles_page(&mut self, ui: &mut egui::Ui, snapshot: &AppSnapshot) {
        if self.editor.is_some() {
            self.render_editor(ui);
            return;
        }

        if snapshot.profiles.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.heading("开始使用 SS Client");
                ui.add_space(8.0);
                ui.label(
                    RichText::new("添加一个 Shadowsocks 节点，或粘贴 SIP002 分享链接导入。")
                        .color(MUTED),
                );
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if ui.button("添加节点").clicked() {
                        self.open_new_editor();
                    }
                    if ui.button("导入 SIP002").clicked() {
                        self.import_open = true;
                        self.import_error = None;
                    }
                });
            });
            return;
        }

        let Some(profile) = snapshot
            .selected_profile
            .and_then(|id| snapshot.profile(id))
            .cloned()
        else {
            ui.label("请选择一个节点");
            return;
        };

        let is_active = snapshot.connection.active_profile() == Some(profile.id);
        let has_secret = snapshot.has_secret(profile.id);
        let busy = snapshot.connection.is_busy();

        ui.horizontal(|ui| {
            ui.heading(&profile.name);
            if is_active {
                ui.label(RichText::new("当前连接").color(GREEN).strong());
            }
        });
        ui.label(RichText::new(format!("{}:{}", profile.server, profile.port)).color(MUTED));
        ui.add_space(8.0);

        ui.group(|ui| {
            ui.label(RichText::new("节点信息").strong());
            egui::Grid::new("profile-info")
                .num_columns(2)
                .spacing([24.0, 6.0])
                .show(ui, |ui| {
                    ui.label("服务器");
                    ui.label(format!("{}:{}", profile.server, profile.port));
                    ui.end_row();
                    ui.label("加密方式");
                    ui.label(&profile.method);
                    ui.end_row();
                    ui.label("密码");
                    if has_secret {
                        ui.label(RichText::new("已保存到 Windows 凭据管理器").color(GREEN));
                    } else {
                        ui.label(RichText::new("未保存").color(RED));
                    }
                    ui.end_row();
                });
        });
        ui.add_space(8.0);

        ui.group(|ui| {
            ui.label(RichText::new("连接状态").strong());
            match &snapshot.connection {
                ConnectionState::Disconnected => {
                    ui.label(RichText::new("未连接").color(MUTED));
                    ui.label(
                        RichText::new(format!(
                            "连接后监听 127.0.0.1:{} (SOCKS5) 与 127.0.0.1:{} (HTTP)",
                            snapshot.settings.local_socks_port, snapshot.settings.local_http_port
                        ))
                        .small()
                        .color(MUTED),
                    );
                }
                ConnectionState::Connecting { .. } => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("正在连接并启动本地代理...");
                    });
                }
                ConnectionState::Disconnecting { .. } => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("正在恢复系统代理并停止本地代理...");
                    });
                }
                ConnectionState::Connected {
                    profile_id,
                    socks_port,
                    http_port,
                    system_proxy_applied,
                } => {
                    if *profile_id == profile.id {
                        ui.label(RichText::new("已连接").color(GREEN).strong());
                    } else if let Some(active) = snapshot.profile(*profile_id) {
                        ui.label(
                            RichText::new(format!("当前连接的是另一个节点: {}", active.name))
                                .color(YELLOW),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.label(format!("SOCKS5: 127.0.0.1:{socks_port}"));
                        if ui.small_button("复制").clicked() {
                            ui.ctx().copy_text(format!("127.0.0.1:{socks_port}"));
                        }
                        ui.separator();
                        ui.label(format!("HTTP: 127.0.0.1:{http_port}"));
                        if ui.small_button("复制").clicked() {
                            ui.ctx().copy_text(format!("127.0.0.1:{http_port}"));
                        }
                    });
                    if *system_proxy_applied {
                        ui.label(RichText::new("Windows 系统代理已设置").color(GREEN));
                    } else if snapshot.platform.system_proxy {
                        ui.label(RichText::new("未设置系统代理（仅本地代理）").color(MUTED));
                    } else {
                        ui.label(
                            RichText::new("当前平台不支持系统代理（仅本地代理）").color(MUTED),
                        );
                    }
                }
            }
        });
        ui.add_space(8.0);

        ui.group(|ui| {
            ui.label(RichText::new("延迟测试").strong());
            match &snapshot.probe {
                ProbeState::Idle => {
                    ui.label(RichText::new("尚未测试").color(MUTED));
                }
                ProbeState::Testing { .. } => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("正在通过本地代理探测...");
                    });
                }
                ProbeState::Success {
                    latency_ms,
                    status,
                    checked_at,
                } => {
                    ui.label(
                        RichText::new(format!(
                            "{latency_ms} ms · HTTP {status} · {}",
                            checked_at.format("%H:%M:%S")
                        ))
                        .color(GREEN),
                    );
                }
                ProbeState::Failed {
                    message,
                    checked_at,
                } => {
                    ui.label(
                        RichText::new(format!(
                            "失败: {message}（{}）",
                            checked_at.format("%H:%M:%S")
                        ))
                        .color(RED),
                    );
                }
            }
            ui.label(
                RichText::new(format!("探测地址: {}", snapshot.settings.probe_url))
                    .small()
                    .color(MUTED),
            );
        });
        ui.add_space(10.0);

        let mut edit = false;
        let mut delete = false;
        let mut export = false;
        let mut probe = false;

        ui.horizontal_wrapped(|ui| {
            let probe_enabled = snapshot.connection.is_connected() && !snapshot.probe.is_testing();
            let probe_response = ui.add_enabled(
                probe_enabled,
                egui::Button::new(if snapshot.probe.is_testing() {
                    "测试中..."
                } else {
                    "延迟测试"
                }),
            );
            if probe_response.clicked() {
                probe = true;
            }
            if !snapshot.connection.is_connected() {
                probe_response.on_disabled_hover_text("请先连接节点");
            }

            let edit_response = ui.add_enabled(!is_active && !busy, egui::Button::new("编辑"));
            if edit_response.clicked() {
                edit = true;
            }
            if is_active {
                edit_response.on_disabled_hover_text("请先断开连接再编辑当前节点");
            }

            let delete_response = ui.add_enabled(!is_active && !busy, egui::Button::new("删除"));
            if delete_response.clicked() {
                delete = true;
            }
            if is_active {
                delete_response.on_disabled_hover_text("请先断开连接再删除当前节点");
            }

            let export_response = ui.add_enabled(has_secret, egui::Button::new("复制 SIP002"));
            if export_response.clicked() {
                export = true;
            }
            if !has_secret {
                export_response.on_disabled_hover_text("该节点尚未保存密码");
            }
        });

        if edit {
            self.open_edit_editor(&profile, has_secret);
        }
        if delete {
            self.confirm_delete = Some(profile.id);
        }
        if export {
            self.send(Command::ExportSip002 { id: profile.id });
        }
        if probe {
            self.send(Command::Probe);
        }
    }

    fn render_editor(&mut self, ui: &mut egui::Ui) {
        let mut save = false;
        let mut cancel = false;

        if let Some(editor) = self.editor.as_mut() {
            ui.horizontal(|ui| {
                ui.heading(if editor.is_new {
                    "添加节点"
                } else {
                    "编辑节点"
                });
                if ui.button("返回").clicked() {
                    cancel = true;
                }
            });
            ui.add_space(10.0);

            egui::Grid::new("profile-editor")
                .num_columns(2)
                .spacing([14.0, 12.0])
                .show(ui, |ui| {
                    ui.label("名称");
                    ui.add(
                        TextEdit::singleline(&mut editor.name)
                            .desired_width(360.0)
                            .hint_text("例如: 东京节点"),
                    );
                    ui.end_row();

                    ui.label("服务器");
                    ui.add(
                        TextEdit::singleline(&mut editor.server)
                            .desired_width(360.0)
                            .hint_text("域名或 IP 地址"),
                    );
                    ui.end_row();

                    ui.label("端口");
                    ui.add(
                        TextEdit::singleline(&mut editor.port)
                            .desired_width(120.0)
                            .hint_text("8388"),
                    );
                    ui.end_row();

                    ui.label("加密方式");
                    egui::ComboBox::from_id_salt("editor-method")
                        .selected_text(editor.method.clone())
                        .width(360.0)
                        .show_ui(ui, |ui| {
                            for method in SUPPORTED_METHODS {
                                ui.selectable_value(
                                    &mut editor.method,
                                    (*method).to_owned(),
                                    *method,
                                );
                            }
                        });
                    ui.end_row();

                    ui.label("密码 / 密钥");
                    ui.add(
                        TextEdit::singleline(&mut editor.secret)
                            .password(true)
                            .desired_width(360.0)
                            .hint_text(if editor.has_existing_secret {
                                "留空则保留已保存的密码"
                            } else if editor.method.starts_with("2022-") {
                                "2022 预共享密钥（Base64）"
                            } else {
                                "节点密码"
                            }),
                    );
                    ui.end_row();
                });

            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "提示: 2022 加密方式使用 Base64 预共享密钥；当前版本不支持插件节点。",
                )
                .small()
                .color(MUTED),
            );

            if let Some(error) = &editor.error {
                ui.add_space(6.0);
                ui.colored_label(RED, error);
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("保存").clicked() {
                    save = true;
                }
                if ui.button("取消").clicked() {
                    cancel = true;
                }
            });
        }

        if save {
            self.save_editor();
        }
        if cancel {
            self.editor = None;
        }
    }

    fn render_settings_page(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &AppSnapshot,
        capabilities: &PlatformCapabilities,
    ) {
        if !self.settings_dirty {
            self.settings_draft = SettingsUi::from_settings(&snapshot.settings);
        }

        let mut dirty = false;
        let mut save = false;
        let mut reset = false;
        let inline_error = self.settings_error.clone();

        {
            let draft = &mut self.settings_draft;
            ui.heading("设置");
            ui.add_space(10.0);

            ui.group(|ui| {
                ui.label(RichText::new("本地代理").strong());
                ui.label(
                    RichText::new("SOCKS5 与 HTTP 入口仅监听 127.0.0.1，不提供局域网共享。")
                        .small()
                        .color(MUTED),
                );
                ui.add_space(4.0);
                egui::Grid::new("settings-local")
                    .num_columns(2)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("SOCKS5 端口");
                        dirty |= ui
                            .add(
                                TextEdit::singleline(&mut draft.local_socks_port)
                                    .desired_width(120.0),
                            )
                            .changed();
                        ui.end_row();
                        ui.label("HTTP 端口");
                        dirty |= ui
                            .add(
                                TextEdit::singleline(&mut draft.local_http_port)
                                    .desired_width(120.0),
                            )
                            .changed();
                        ui.end_row();
                    });
                ui.label(
                    RichText::new("连接期间修改端口将在下次连接时生效。")
                        .small()
                        .color(MUTED),
                );
            });
            ui.add_space(10.0);

            ui.group(|ui| {
                ui.label(RichText::new("系统代理").strong());
                let checkbox = ui.add_enabled(
                    capabilities.system_proxy,
                    egui::Checkbox::new(
                        &mut draft.auto_system_proxy,
                        "连接时自动设置 Windows 系统代理",
                    ),
                );
                dirty |= checkbox.changed();
                if !capabilities.system_proxy {
                    ui.label(
                        RichText::new("当前平台不支持自动设置系统代理。")
                            .small()
                            .color(YELLOW),
                    );
                }
                ui.label(
                    RichText::new(
                        "只影响读取系统代理的应用；不修改 WinHTTP，也不会替代 TUN 全局模式。",
                    )
                    .small()
                    .color(MUTED),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(
                        draft.auto_system_proxy && capabilities.system_proxy,
                        |ui| {
                            dirty |= ui
                                .radio_value(
                                    &mut draft.system_proxy_mode,
                                    SystemProxyMode::Pac,
                                    "PAC 模式（默认）",
                                )
                                .changed();
                            dirty |= ui
                                .radio_value(
                                    &mut draft.system_proxy_mode,
                                    SystemProxyMode::Manual,
                                    "手动代理模式",
                                )
                                .changed();
                        },
                    );
                });
                ui.label(
                    RichText::new(match draft.system_proxy_mode {
                        SystemProxyMode::Pac => {
                            "PAC 模式在连接期间通过本地 PAC 脚本设置系统代理，按下方规则分流；断开时恢复原设置（包括原有 PAC）。"
                        }
                        SystemProxyMode::Manual => {
                            "手动代理模式直接写入 WinINet 代理设置；检测到系统已配置 PAC 时会拒绝应用并提示。"
                        }
                    })
                    .small()
                    .color(MUTED),
                );
                ui.add_space(4.0);
                if draft.system_proxy_mode == SystemProxyMode::Pac {
                    ui.label("白名单规则（通配符，分号或换行分隔；仅命中项走代理）");
                    if let Some(host) = probe_host(&draft.probe_url) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(host).monospace());
                            ui.label(
                                RichText::new("延迟测试地址，自动包含且不可删除")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                    }
                    dirty |= ui
                        .add(
                            TextEdit::multiline(&mut draft.pac_whitelist_text)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text("*.example.com;*.google.com"),
                        )
                        .changed();
                    ui.label(
                        RichText::new("延迟测试地址会自动加入白名单且不可删除；其余规则可自由编辑。")
                            .small()
                            .color(MUTED),
                    );
                } else {
                    ui.label("绕过列表（WinINet 通配符，分号或换行分隔）");
                    dirty |= ui
                        .add(
                            TextEdit::multiline(&mut draft.bypass_text)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text("localhost;127.*;10.*;172.16.*;192.168.*;<local>"),
                        )
                        .changed();
                }
            });
            ui.add_space(10.0);

            ui.group(|ui| {
                ui.label(RichText::new("延迟测试").strong());
                egui::Grid::new("settings-probe")
                    .num_columns(2)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("探测 URL");
                        dirty |= ui
                            .add(
                                TextEdit::singleline(&mut draft.probe_url)
                                    .desired_width(420.0)
                                    .hint_text("https://cp.cloudflare.com/generate_204"),
                            )
                            .changed();
                        ui.end_row();
                    });
            });
            ui.add_space(10.0);

            ui.group(|ui| {
                ui.label(RichText::new("启动与托盘").strong());
                dirty |= ui
                    .checkbox(&mut draft.start_minimized, "启动时最小化到托盘")
                    .changed();
                dirty |= ui
                    .checkbox(&mut draft.close_to_tray, "关闭窗口时最小化到托盘")
                    .changed();
                let login_checkbox = ui.add_enabled(
                    capabilities.autostart,
                    egui::Checkbox::new(&mut draft.launch_at_login, "登录 Windows 后自动启动"),
                );
                dirty |= login_checkbox.changed();
                if !capabilities.autostart {
                    ui.label(
                        RichText::new("当前平台不支持开机启动。")
                            .small()
                            .color(YELLOW),
                    );
                }
            });
            ui.add_space(10.0);

            if let Some(error) = &inline_error {
                ui.colored_label(RED, error);
                ui.add_space(6.0);
            }

            ui.horizontal(|ui| {
                if ui.button("保存设置").clicked() {
                    save = true;
                }
                if ui.button("放弃修改").clicked() {
                    reset = true;
                }
            });

            ui.add_space(12.0);
            ui.label(
                RichText::new(format!("配置文件: {}", snapshot.config_path))
                    .small()
                    .color(MUTED),
            );
            ui.label(
                RichText::new(format!("日志目录: {}", snapshot.log_dir))
                    .small()
                    .color(MUTED),
            );
        }

        if dirty {
            self.settings_dirty = true;
        }
        if reset {
            self.settings_draft = SettingsUi::from_settings(&snapshot.settings);
            self.settings_dirty = false;
            self.settings_error = None;
            return;
        }
        if save {
            match self.settings_draft.to_settings(snapshot.selected_profile) {
                Ok(settings) => {
                    self.settings_dirty = false;
                    self.settings_error = None;
                    self.send(Command::UpdateSettings { settings });
                }
                Err(err) => {
                    self.settings_error = Some(err);
                }
            }
        }
    }

    fn render_logs_page(&mut self, ui: &mut egui::Ui, snapshot: &AppSnapshot) {
        let mut refresh = false;
        let mut open_dir = false;
        let mut filter_changed = false;

        ui.horizontal(|ui| {
            ui.heading("日志");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("打开日志目录").clicked() {
                    open_dir = true;
                }
                if ui.button("刷新").clicked() {
                    refresh = true;
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label("级别");
            let previous = self.log_filter;
            egui::ComboBox::from_id_salt("log-filter")
                .selected_text(self.log_filter.label())
                .show_ui(ui, |ui| {
                    for filter in [
                        LogFilter::All,
                        LogFilter::Info,
                        LogFilter::Warn,
                        LogFilter::Error,
                    ] {
                        ui.selectable_value(&mut self.log_filter, filter, filter.label());
                    }
                });
            filter_changed = previous != self.log_filter;
            ui.label(
                RichText::new(format!(
                    "共 {} 行（最多显示最近 1500 行）",
                    self.log_lines.len()
                ))
                .small()
                .color(MUTED),
            );
        });
        ui.separator();

        if refresh {
            self.reload_logs();
        }
        let log_dir = snapshot.log_dir.clone();
        if open_dir {
            open_directory(Path::new(&log_dir));
        }

        let filter = self.log_filter;
        let filtered: Vec<&String> = self
            .log_lines
            .iter()
            .filter(|line| filter.matches(line))
            .collect();
        let _ = filter_changed;

        if filtered.is_empty() {
            ui.add_space(20.0);
            ui.label(RichText::new("暂无匹配的日志").color(MUTED));
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("log-scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in filtered {
                    ui.add(
                        egui::Label::new(RichText::new(line).monospace())
                            .wrap()
                            .selectable(true),
                    );
                }
            });
    }

    fn render_import_dialog(&mut self, ctx: &egui::Context) {
        if !self.import_open {
            return;
        }
        let mut open = self.import_open;
        let mut uri = std::mem::take(&mut self.import_uri);
        let error = self.import_error.take();
        let mut submit = false;
        let mut cancel = false;

        egui::Window::new("导入 SIP002")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("粘贴 SIP002 分享链接（支持 AEAD 与 2022 加密方式，不支持插件）：");
                ui.add_space(6.0);
                ui.add(
                    TextEdit::multiline(&mut uri)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .hint_text("ss://..."),
                );
                if let Some(error) = &error {
                    ui.add_space(4.0);
                    ui.colored_label(RED, error);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("导入").clicked() {
                        submit = true;
                    }
                    if ui.button("取消").clicked() {
                        cancel = true;
                    }
                });
            });

        self.import_uri = uri;
        self.import_error = error;

        if submit {
            let trimmed = self.import_uri.trim().to_owned();
            match ss_client_engine::parse_sip002(&trimmed) {
                Ok(_) => {
                    self.send(Command::ImportSip002 { uri: trimmed });
                    self.import_open = false;
                    self.import_uri.clear();
                    self.import_error = None;
                    self.page = Page::Profiles;
                }
                Err(err) => {
                    self.import_error = Some(format!("导入失败: {err}"));
                }
            }
        } else if cancel || !open {
            self.import_open = false;
            self.import_uri.clear();
            self.import_error = None;
        }
    }

    fn render_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.confirm_delete else {
            return;
        };
        let name = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.profile(id))
            .map(|profile| profile.name.clone())
            .unwrap_or_else(|| "该节点".to_owned());
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("确认删除")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!(
                    "确定删除节点“{name}”吗？此操作会同时删除已保存的密码。"
                ));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("删除").clicked() {
                        confirm = true;
                    }
                    if ui.button("取消").clicked() {
                        cancel = true;
                    }
                });
            });

        if confirm {
            self.send(Command::DeleteProfile { id });
            self.confirm_delete = None;
        } else if cancel {
            self.confirm_delete = None;
        }
    }
}

impl eframe::App for DesktopApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_controller(ctx);

        let tray_actions = TrayManager::poll_actions();
        for action in tray_actions {
            match action {
                TrayAction::ShowWindow => self.show_window(ctx),
                TrayAction::ToggleConnection => self.toggle_connection(),
                TrayAction::Quit => self.request_shutdown(ctx),
            }
        }

        if self
            .single_instance
            .as_ref()
            .is_some_and(SingleInstance::poll_activate)
        {
            self.show_window(ctx);
        }

        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            let close_to_tray = self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.settings.close_to_tray)
                && self.tray.is_some();
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if close_to_tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                self.request_shutdown(ctx);
            }
        }

        if let Some(snapshot) = self.snapshot.clone() {
            let (connected, toggle_enabled, tooltip) = self.tray_status(&snapshot);
            if let Some(tray) = self.tray.as_mut() {
                tray.update_status(connected, toggle_enabled, &tooltip);
            }

            if !self.initial_minimize_done {
                self.initial_minimize_done = true;
                if snapshot.settings.start_minimized && self.tray.is_some() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                }
            }
        }

        ctx.request_repaint_after(Duration::from_millis(150));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if self.snapshot.is_none() {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.spinner();
                    ui.label("正在加载...");
                });
            });
            self.render_import_dialog(&ctx);
            return;
        }

        egui::Panel::top("header").show(ui, |ui| self.render_header(ui));
        egui::Panel::left("sidebar")
            .resizable(false)
            .default_size(260.0)
            .show(ui, |ui| self.render_sidebar(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            let Some(snapshot) = self.snapshot.clone() else {
                return;
            };
            self.render_notice(ui, &snapshot);
            self.render_proxy_warning(ui, &snapshot);
            match self.page {
                Page::Profiles => {
                    egui::ScrollArea::vertical()
                        .id_salt("profiles-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.render_profiles_page(ui, &snapshot));
                }
                Page::Settings => {
                    egui::ScrollArea::vertical()
                        .id_salt("settings-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.render_settings_page(ui, &snapshot, &snapshot.platform)
                        });
                }
                Page::Logs => self.render_logs_page(ui, &snapshot),
            }
        });

        self.render_import_dialog(&ctx);
        self.render_delete_dialog(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        info!("桌面窗口已关闭");
    }
}

fn install_fonts(ctx: &egui::Context) {
    let families = [FontFamily::Proportional, FontFamily::Monospace]
        .into_iter()
        .map(|family| InsertFontFamily {
            family,
            priority: FontPriority::Lowest,
        })
        .collect();
    ctx.add_font(FontInsert::new(
        "Noto Sans SC",
        FontData::from_static(BUNDLED_CJK_FONT),
        families,
    ));
}

const HINT_TEXT_SIZE: f32 = 12.0;

fn install_text_styles(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::proportional(HINT_TEXT_SIZE),
        );
    });
}

pub fn run_app(
    paths: crate::paths::AppPaths,
    runtime: tokio::runtime::Handle,
    single_instance: Option<SingleInstance>,
) -> eframe::Result<()> {
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SS Client")
            .with_inner_size([1020.0, 700.0])
            .with_min_inner_size([860.0, 580.0])
            .with_icon(egui_icon()),
        system_font_fallback: false,
        ..Default::default()
    };

    let config_store = Arc::new(ss_client_core::FileConfigStore::new(&paths.config_file));
    let journal_store = Arc::new(ss_client_core::FileJournalStore::new(&paths.journal_file));
    let config_path = paths.config_file.display().to_string();
    let log_dir = paths.log_dir.display().to_string();

    eframe::run_native(
        "SS Client",
        native_options,
        Box::new(move |cc| {
            let wake_ctx = cc.egui_ctx.clone();
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());
            let controller = ControllerClient::spawn(
                ControllerParams {
                    config_store,
                    journal_store,
                    secrets: ss_client_platform::default_secret_store(),
                    system_proxy: ss_client_platform::default_system_proxy(),
                    autostart: ss_client_platform::default_autostart(),
                    capabilities: ss_client_platform::capabilities(),
                    config_path,
                    log_dir,
                },
                &runtime,
                wake,
            );
            Ok(Box::new(DesktopApp::new(cc, controller, single_instance)))
        }),
    )
}
