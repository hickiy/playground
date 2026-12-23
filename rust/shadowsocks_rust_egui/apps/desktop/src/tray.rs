use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::icon::rgba_icon;

pub enum TrayAction {
    ShowWindow,
    ToggleConnection,
    Quit,
}

pub struct TrayManager {
    tray: TrayIcon,
    toggle_item: MenuItem,
    last_connected: Option<bool>,
    last_toggle_enabled: Option<bool>,
}

impl TrayManager {
    pub fn new() -> Result<Self, String> {
        let show_item = MenuItem::with_id("tray-show", "显示主窗口", true, None);
        let toggle_item = MenuItem::with_id("tray-toggle", "连接 / 断开", true, None);
        let quit_item = MenuItem::with_id("tray-quit", "退出", true, None);
        let separator = PredefinedMenuItem::separator();

        let menu = Menu::new();
        menu.append_items(&[&show_item, &separator, &toggle_item, &quit_item])
            .map_err(|err| format!("创建托盘菜单失败: {err}"))?;

        let tray = TrayIconBuilder::new()
            .with_tooltip("SS Client - 未连接")
            .with_icon(make_icon(false)?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|err| format!("创建托盘图标失败: {err}"))?;

        Ok(Self {
            tray,
            toggle_item,
            last_connected: None,
            last_toggle_enabled: None,
        })
    }

    pub fn update_status(&mut self, connected: bool, toggle_enabled: bool, tooltip: &str) {
        if self.last_connected != Some(connected) {
            if let Ok(icon) = make_icon(connected) {
                let _ = self.tray.set_icon(Some(icon));
            }
            self.last_connected = Some(connected);
        }
        if self.last_toggle_enabled != Some(toggle_enabled) {
            self.toggle_item.set_enabled(toggle_enabled);
            self.last_toggle_enabled = Some(toggle_enabled);
        }
        let _ = self.tray.set_tooltip(Some(tooltip));
    }

    pub fn poll_actions() -> Vec<TrayAction> {
        let mut actions = Vec::new();

        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id.0.as_str() {
                "tray-show" => actions.push(TrayAction::ShowWindow),
                "tray-toggle" => actions.push(TrayAction::ToggleConnection),
                "tray-quit" => actions.push(TrayAction::Quit),
                _ => {}
            }
        }

        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => actions.push(TrayAction::ShowWindow),
                _ => {}
            }
        }

        actions
    }
}

fn make_icon(connected: bool) -> Result<Icon, String> {
    let size = 32;
    Icon::from_rgba(rgba_icon(size, connected), size, size)
        .map_err(|err| format!("创建托盘图标失败: {err}"))
}
