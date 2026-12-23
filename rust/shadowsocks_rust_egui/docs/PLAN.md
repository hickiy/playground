# Shadowsocks Rust + egui 跨平台代理客户端规划

> 文档状态：v0.1 已落地（实现记录见第 16 节）；v0.2 新增 PAC 系统代理模式（见第 17 节）  
> 更新日期：2026-12-23  
> 第一阶段目标平台：Windows 10/11 x64  
> 技术栈：Rust、shadowsocks-rust、egui / eframe

## 目录

- [1. 背景与目标](#1-背景与目标)
- [2. 设计原则与关键决策](#2-设计原则与关键决策)
- [3. 功能范围](#3-功能范围)
- [4. 技术选型](#4-技术选型)
- [5. 总体架构](#5-总体架构)
- [6. 核心设计](#6-核心设计)
- [7. UI / UX 规划](#7-ui--ux-规划)
- [8. 安全与隐私](#8-安全与隐私)
- [9. 测试策略](#9-测试策略)
- [10. 里程碑与任务拆解](#10-里程碑与任务拆解)
- [11. v0.1 验收标准](#11-v01-验收标准)
- [12. 风险与应对](#12-风险与应对)
- [13. 后续演进](#13-后续演进)
- [14. 待决事项](#14-待决事项)
- [15. 下一步](#15-下一步)
- [16. v0.1 实现记录](#16-v01-实现记录)
- [17. v0.2 实现记录：PAC 系统代理模式](#17-v02-实现记录pac-系统代理模式)

---

## 1. 背景与目标

### 1.1 项目目标

基于 `shadowsocks-rust` 的代理能力与 `egui` 的跨平台原生 GUI，开发一个跨平台代理客户端。

实施顺序：

1. 先交付 Windows 10/11 x64 可用的 v0.1。
2. 在核心、平台适配、UI 之间建立清晰边界。
3. 后续扩展 TUN、规则分流、订阅能力以及 macOS / Linux 平台。

### 1.2 第一阶段成功标准

v0.1 的核心不是“功能多”，而是：

- 能稳定连接 Shadowsocks 服务端。
- 能正确设置并恢复 Windows 系统代理。
- 进程异常退出后，不把用户的系统网络设置留在损坏状态。
- 密码等敏感信息不以明文落盘。
- 架构上不把 Windows 专用逻辑泄漏到核心与 UI。

### 1.3 假设

- 工作名使用 `ss-client`，正式产品名待定。
- 第一阶段面向 TCP 代理场景；SOCKS5 UDP 行为在 M0 验证，不作为 v0.1 强制验收项。
- 不修改用户的 PAC、WinHTTP 等系统设置，除非 M0 验证后有明确、可恢复的设计。
- 不实现 Shadowsocks 服务端，仅实现客户端。
- 遵循上游 `shadowsocks-rust` 与依赖库许可证，中文字体使用可再分发的开源字体并附带许可证。

---

## 2. 设计原则与关键决策

### 2.1 设计原则

1. **系统网络设置安全优先**：宁可断开失败，也不留下指向已关闭端口的系统代理。
2. **平台差异隔离**：`core` 不依赖 egui、Tokio、`shadowsocks-service` 或操作系统 API。
3. **状态单一所有者**：连接生命周期由 Controller actor 串行管理，UI 只渲染快照、发送命令。
4. **复用上游实现**：加密、协议、SIP002 解析优先复用 `shadowsocks-rust`，不重复实现协议细节。
5. **简单优先**：不为尚未实现的 TUN 或第二引擎预建抽象；等需求落地再抽象。
6. **失败可回滚**：连接、系统代理修改、退出恢复都必须有明确的回滚路径。
7. **敏感信息最小化**：密码不写入配置文件、日志、错误信息。

### 2.2 关键决策

| 领域 | 决策 | 说明 |
|---|---|---|
| 引擎集成 | 进程内依赖 `shadowsocks-service`，不启动 `sslocal` 子进程 | 生命周期、日志、打包更可控；先锁定上游 1.25.x，提交 `Cargo.lock` |
| 代理入口 | SOCKS5 与 HTTP 均绑定 `127.0.0.1` | 不提供局域网共享；避免本地代理被外部主机访问 |
| 系统代理 | v0.1 使用 Windows WinINet 系统代理 | 系统代理仅指向本地 HTTP 端口，不写 `socks=`，避免应用本地解析 DNS |
| 全局模式 | TUN 放到 v0.2 | 涉及管理员权限、路由与 DNS 清理，不进入 v0.1 |
| 线程模型 | UI 主线程 + 独立 Tokio 运行时 + Controller actor | UI 不做网络或注册表 I/O；通过消息通道通信 |
| 平台边界 | `platform` 实现 `core` 中定义的平台 trait | Windows 先行；macOS / Linux 后续补实现 |
| 协议范围 | Shadowsocks AEAD 与 2022 密码套件 | 拒绝不安全的流密码；插件 v0.1 不支持并明确报错 |
| 凭据存储 | `keyring` 写入 Windows Credential Manager | 不使用明文配置兜底 |
| UI | `eframe` / `egui` + `tray-icon` | 内置 OFL 许可中文字体；先使用 glow 渲染器，必要时评估 wgpu |
| 渲染器 | 默认 glow，遇到兼容问题再切 wgpu | 保持可逆，不提前增加复杂度 |
| 错误处理 | 库层结构化错误，UI 映射为用户文案 | 不向用户暴露原始堆栈，不记录敏感信息 |

---

## 3. 功能范围

### 3.1 v0.1 必须完成（P0）

| 模块 | 需求 | 说明 |
|---|---|---|
| 节点管理 | 手动新增、编辑、删除节点 | 校验必填项、端口范围、协议/加密方式 |
| 节点管理 | SIP002 URI 导入 / 导出 | 复用上游解析；非法或带不支持插件的 URI 给出明确错误 |
| 节点管理 | 节点持久化与排序 | 重启后保留节点、设置、上次选中项 |
| 本地代理 | 启动 SOCKS5 与 HTTP 本地入口 | 默认 SOCKS5 `10808`、HTTP `1080`，只监听 `127.0.0.1` |
| 连接控制 | 连接 / 断开 / 状态展示 | 状态机串行管理，失败自动回滚 |
| 系统代理 | 连接后设置 Windows 系统代理 | 可配置“连接时自动设置” |
| 系统代理 | 断开 / 退出时恢复原设置 | 保存快照，失败时重试，不静默破坏网络 |
| 系统代理 | 异常退出后的启动恢复 | 恢复日志 + 启动比对，不覆盖用户外部修改 |
| 延迟测试 | 通过本地代理访问可配置探测 URL | 不硬编码单一外部站点；连接后异步执行 |
| 日志 | 应用日志与日志查看 | 滚动日志文件；密码、URI userinfo 等敏感字段脱敏 |
| 桌面体验 | 托盘图标、最小化到托盘、单实例 | 退出托盘时执行完整清理流程 |
| 配置 | 原子写入、版本字段 | 为后续配置迁移留出空间 |
| 安全 | 仅允许 AEAD / 2022 密码套件 | 不开放 `rc4-md5`、`aes-*-cfb` 等不安全流密码 |

### 3.2 暂不支持

- TUN / 全局虚拟网卡模式。
- 按应用分流、完整规则引擎、DNS 劫持与防泄漏。
- 订阅（SIP008）、远程配置、自动更新。
- `v2ray-plugin`、`obfs-local` 等外部插件。
- WinHTTP 代理、Windows 服务模式。
- macOS / Linux 平台实现与打包。
- 多跳、负载均衡、SS 服务端功能。

> v0.1 的“系统代理”只覆盖读取 WinINet 设置的应用（Edge、Chrome 及多数桌面应用）。不读取系统代理的程序需要 TUN，UI 不宣称“全局代理”。

### 3.3 后续版本（规划）

| 版本 | 目标 |
|---|---|
| v0.2 | PAC 系统代理模式（默认）、TUN 模式、规则与 DNS、提权助手 |
| v0.3 | macOS 平台支持（系统代理、Keychain、LaunchAgent、单实例） |
| 后续 | 订阅（SIP008）、插件支持、自动更新、Linux 适配、安装包、代码签名、迁移升级 |

---

## 4. 技术选型

| 组件 | 选择 | 说明 |
|---|---|---|
| 语言 | Rust 2024 edition | 上游当前版本声明 `rust-version = 1.91`，使用 `rust-toolchain.toml` 与 `Cargo.lock` 锁定 |
| 代理引擎 | `shadowsocks-service` 1.25.x | 使用 local SOCKS5 / HTTP 服务；仅启用 local、SOCKS5、HTTP、AEAD、2022 所需 feature |
| GUI | `eframe` / `egui` 最新稳定版 | 窗口、控件、设置、日志查看；实施时锁定版本 |
| 托盘 | `tray-icon` | M0 验证与 eframe 事件循环集成 |
| 异步运行时 | `tokio` | Controller、本地代理服务、探测任务 |
| 配置 | `serde` + `serde_json` | 应用自有配置；带 `schema_version` |
| 凭据 | `keyring` | Windows Credential Manager；后续映射 Keychain / Secret Service |
| Windows API | `windows-sys` + `winreg` | WinINet 通知 API 与注册表读写 |
| 日志 | `tracing` + 滚动文件 appender | 统一应用日志；接入上游日志时做敏感信息过滤 |
| 单实例 | `single-instance` 或等价实现 | 第二次启动聚焦已有窗口 |
| 路径 | `directories` | 配置、日志等目录跨平台定位 |
| 字体 | OFL 许可中文字体 | 内置到应用，避免依赖系统字体 |
| 权限/提权 | v0.1 不需要管理员权限 | TUN 的提权方案在 v0.2 单独设计 |

依赖版本在实施时以最新稳定版为准，并提交 `Cargo.lock`，不在此规划中写死 UI/工具库的具体版本号。

---

## 5. 总体架构

### 5.1 架构图

```text
┌────────────────────────┐    Command     ┌──────────────────────────────┐
│ apps/desktop (egui)    │ ─────────────▶ │ Controller actor (Tokio)     │
│ 仅保存 Snapshot/发命令  │ ◀───────────── │ 串行化状态、生命周期、回滚   │
└────────────────────────┘ Event/Snapshot └──────┬──────────────┬────────┘
                                                  │              │
                                      ┌───────────▼─────┐  ┌─────▼─────────────┐
                                      │ engine          │  │ platform          │
                                      │ shadowsocks-    │  │ WinINet / keyring │
                                      │ service local   │  │ autostart / paths │
                                      └───────────┬─────┘  └─────┬─────────────┘
                                                  └──────┬───────┘
                                                         ▼
                                                       core
                                             模型 / 状态机 / 配置 / 端口
```

### 5.2 目录规划

```text
shadowsocks_rust_egui/
├─ Cargo.toml                 # workspace
├─ rust-toolchain.toml
├─ Cargo.lock
├─ apps/
│  └─ desktop/                # main、UI、托盘、channel 装配
├─ crates/
│  ├─ core/                   # 领域模型、状态机、配置仓库、平台 trait
│  ├─ engine/                 # shadowsocks-service 适配与生命周期
│  └─ platform/               # platform trait 实现，按 cfg 选择平台
├─ assets/                    # 图标、中文字体、许可证
├─ docs/                      # 规划、架构决策、发布说明
└─ tests/                     # 跨 crate 集成测试
```

### 5.3 Crate 职责与依赖

| Crate | 职责 | 禁止事项 | 依赖方向 |
|---|---|---|---|
| `core` | 领域模型、配置 schema、状态机、命令/事件类型、平台 trait 定义、校验逻辑 | 不依赖 UI、Tokio、shadowsocks、Windows API | 最底层 |
| `engine` | 把节点模型转换为上游配置；启动/停止本地代理；映射上游错误；延迟测试 | 不直接修改系统代理；不持有 UI 状态 | `engine → core` |
| `platform` | 系统代理、自动启动、凭据存储、单实例等平台能力 | 不包含 UI 与代理协议逻辑 | `platform → core` |
| `apps/desktop` | eframe 界面、托盘、Controller 装配、通道、用户文案映射 | 不直接调用 `shadowsocks-service` 或注册表 API | `desktop → engine / platform / core` |

不为假设中的未来引擎提前造 trait。等 TUN 真正落地时，再抽象引擎接口。

### 5.4 平台抽象

| 抽象 | 职责 | Windows v0.1 实现 | 后续平台映射 |
|---|---|---|---|
| `SystemProxy` | 读取快照、应用代理、恢复、检测外部变化 | WinINet 注册表 + `InternetSetOptionW` | macOS：SystemConfiguration；Linux：优先 TUN |
| `SecretStore` | 保存/读取/删除节点密码 | Windows Credential Manager | macOS：Keychain；Linux：Secret Service |
| `Autostart` | 查询/设置开机启动 | 当前用户 `Run` 注册表项 | macOS：LaunchAgent；Linux：XDG autostart |
| `PlatformCapabilities` | 告知 UI 当前平台支持哪些能力 | 支持系统代理；不支持 TUN | 各平台按实现返回 |

UI 根据 `PlatformCapabilities` 显示或禁用功能，禁止在 UI 中散落 `cfg(windows)`。

### 5.5 线程模型与消息

- **UI 主线程**：运行 eframe 事件循环，只读写界面状态、渲染 `Snapshot`、发送 `Command`。
- **Tokio 运行时**：运行 Controller actor、上游本地服务、探测任务。
- **Controller actor**：唯一的状态所有者，串行处理连接、断开、设置修改、系统代理操作、退出；内部不共享可变状态锁。
- **通信**：
  - UI → Controller：`Command` 通道（如 `Connect`、`Disconnect`、`UpdateSettings`、`Probe`、`Quit`）。
  - Controller → UI：`Event` / `Snapshot` 通道。
  - 收到事件后调用 `egui::Context::request_repaint()`；连接/探测进行中允许定时重绘。
- **阻塞操作**：凭据库读写、文件落盘等可能阻塞的操作放到 `spawn_blocking`，不在 UI 线程执行。
- **退出协调**：窗口关闭与托盘退出区分处理；真正退出时等待系统代理恢复与引擎停止完成，超时后保留恢复日志。

---

## 6. 核心设计

### 6.1 领域模型

```text
Profile
  id            : UUID（凭据键）
  name          : 显示名称
  server        : 域名或 IP
  port          : 1..=65535
  method        : AEAD / 2022 密码套件
  plugin        : 预留，v0.1 仅允许为空

Settings
  local_socks_port       : 默认 10808
  local_http_port        : 默认 1080
  auto_system_proxy      : bool
  system_proxy_mode      : pac | manual（v0.2，默认 pac）
  pac_whitelist          : PAC 白名单规则列表（仅命中项走代理）
  bypass_list            : WinINet 绕过列表（手动代理模式的 ProxyOverride）
  probe_url              : 延迟测试 URL
  start_minimized        : bool
  launch_at_login        : bool
  last_selected_profile  : Option<UUID>

AppConfig
  schema_version : u32
  profiles       : Vec<Profile>
  settings       : Settings

ConnectionState
  Disconnected
  Connecting { profile_id }
  Connected { profile_id, endpoints, system_proxy_applied }
  Disconnecting { profile_id }
```

约束：

- 当前连接中的节点不可编辑或删除。
- 密码不进入 `AppConfig`，存储键至少包含应用命名空间与 `profile.id`。
- 密码只在连接时由 Controller 读取并交给引擎，不进入 UI 快照。
- 配置文件、恢复日志均带版本字段，便于迁移。
- 导出 SIP002 属于显式操作，会临时从凭据库读取密码并提示敏感信息风险。

### 6.2 状态机

```text
Disconnected ──Connect──▶ Connecting ──本地服务就绪──▶ Connected
     ▲                         │                          │
     │                         │ 启动失败/系统代理失败     │ Disconnect
     │                         ▼                          ▼
     └──── 清理回滚 ◀──────── Error ◀── 回滚             Disconnecting
                                                            │
                                                            ▼
                                                       Disconnected
```

关键规则：

| 场景 | 状态变化 | 行为 |
|---|---|---|
| 本地服务启动失败（端口占用、配置错误等） | `Connecting → Disconnected` | 返回明确错误，无系统代理残留 |
| 系统代理应用失败 | `Connecting → Disconnected` | 停止本地服务，清理恢复日志，返回错误 |
| 系统代理恢复失败 | 保持 `Connected` | 不停止本地服务，提示重试；恢复日志保留 |
| 用户强制退出且恢复系统代理失败 | 进程退出 | 保留恢复日志，下次启动恢复或提示 |
| 连接中再次点击连接 | 无状态变化 | 忽略/禁用操作 |
| 连接中编辑或删除当前节点 | 无状态变化 | UI 禁用相关操作，Controller 二次校验 |

“已连接”表示本地代理服务就绪，不保证远端一定能出网；远端可用性由延迟测试单独展示。

### 6.3 连接流程

1. Controller 校验当前状态、节点配置与密码可用性。
2. 从凭据库读取密码。
3. 将节点转换为上游配置，在 `127.0.0.1` 启动 SOCKS5 与 HTTP 本地服务。
4. 等待服务就绪（监听可用）；若任务提前退出或端口绑定失败，立即回滚并报错。
5. 若启用系统代理：
   1. 读取当前系统代理快照。
   2. 先将恢复日志落盘（含原始快照与即将写入的值）。
   3. 应用系统代理并通知 WinINet 刷新。
6. 进入 `Connected`，返回本地入口信息；异步执行连通性 / 延迟检测。
7. 延迟测试失败不自动断开，只更新“远端不可达/探测失败”展示，避免因为探测 URL 或暂时网络波动误拆连接。

### 6.4 断开与退出

断开顺序：

1. 如果系统代理由本客户端应用，先恢复原设置。
2. 恢复失败：保持本地服务运行、保持 `Connected`，向 UI 报错并允许重试，避免系统代理指向已关闭端口。
3. 恢复成功：停止本地 SOCKS5 / HTTP 服务，等待任务退出并确认端口释放。
4. 清理恢复日志，回到 `Disconnected`。

退出顺序：

1. 托盘“退出”或系统退出事件触发完整清理。
2. 先恢复系统代理，再停止引擎，最后刷新配置与日志。
3. 若恢复失败，不静默退出并把错误配置留在系统中；保留恢复日志，提示用户处理。
4. 窗口关闭按钮默认最小化/隐藏到托盘；托盘不可用时改为确认退出。

### 6.5 崩溃恢复与外部修改

- 恢复日志位于 `%APPDATA%/<应用名>/system-proxy-journal.json`，在修改注册表前先落盘。
- 日志至少记录：
  - 是否处于“已应用”状态。
  - 原始设置快照。
  - 客户端写入的期望值。
  - 时间与版本号。
- 启动时发现未清理日志：
  - 若当前注册表值仍等于客户端写入值：恢复原始快照，并清理日志。
  - 若用户期间手动修改过代理：**不覆盖**被修改的项，其余仍等于客户端写入值的项照常恢复，并向 UI 提示“检测到上次异常退出，但系统代理已被外部修改”。
- 连接期间用户可能手动修改系统代理：断开时先比较当前值与期望值；不一致则提示用户选择，不盲目录回原快照。

### 6.6 Windows 系统代理细节

操作注册表路径：

```text
HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings
```

v0.1 涉及的值：

| 注册表值 | 用途 |
|---|---|
| `ProxyEnable` | 开启/关闭手动代理 |
| `ProxyServer` | 写入 `http=127.0.0.1:<http_port>;https=127.0.0.1:<http_port>` |
| `ProxyOverride` | 绕过列表（WinINet 语法） |
| `AutoConfigURL` / `AutoDetect` 等 | 纳入快照/兼容性判断，不静默修改；具体策略在 M0 验证后确定 |

通知方式：

- 调用 `InternetSetOptionW` 的 `INTERNET_OPTION_SETTINGS_CHANGED` 与 `INTERNET_OPTION_REFRESH`，让系统刷新代理设置。

约束与说明：

- 系统代理只把 `http=`、`https=` 指向本地 HTTP 端口，**不写入 `socks=`**，避免应用自行解析 DNS 或行为不一致。
- 若检测到 PAC（`AutoConfigURL`），不能假设 `ProxyEnable` 会生效。v0.1 手动代理模式选择提示用户关闭；v0.2 新增 PAC 模式，在连接期间临时替换 `AutoConfigURL` 并在断开时按快照恢复。
- `ProxyOverride` 是 WinINet 通配符语法，不按 CIDR 规则实现。默认绕过列表可包含 `localhost;127.*;10.*;172.16.*;192.168.*;<local>`。
- WinHTTP 是独立配置，v0.1 不修改；在 UI/文档中说明“系统代理不等同于全局代理”。
- 系统代理操作只依赖 `HKCU`，v0.1 不需要管理员权限。

### 6.7 本地代理与协议

- 使用 `shadowsocks-service` 的 local SOCKS5 / HTTP 服务，进程内启动，不拉起 `sslocal`。
- 监听地址固定 `127.0.0.1`，默认端口 SOCKS5 `10808`、HTTP `1080`，可在设置中修改。
- 上游 feature 只开启 local、SOCKS5、HTTP、AEAD、2022 所需能力，关闭 server、manager、tun、redir 等无关功能，减少编译时间与二进制体积。
- 仅开放 AEAD 与 2022 密码套件；不安全的流密码不进入 UI 选项。
- SIP002 导入/导出优先复用上游配置/URL 解析，不重复实现协议格式；若上游接口不适合，再独立实现并补充测试向量。
- 插件节点在 v0.1 明确提示“不支持插件”，而不是静默忽略插件参数。
- SOCKS5 UDP ASSOCIATE 行为在 M0 验证；v0.1 验收只强制 TCP。

### 6.8 延迟测试

- 通过本地代理请求可配置的探测 URL（GET/HEAD，带超时）。
- 不与“连接成功”耦合：连接成功只代表本地服务就绪；探测失败只标记远端状态。
- 避免硬编码单一外部站点，允许用户在设置中修改探测 URL。
- 同一时间只允许一个探测任务；断开/切换节点时取消旧任务并递增请求序号，忽略过期结果。
- 失败原因区分：本地代理不可用、超时、HTTP 非 2xx/3xx、用户名密码或协议错误。

### 6.9 配置、凭据与日志

#### 配置目录

| 内容 | Windows 路径 | 说明 |
|---|---|---|
| 应用配置 | `%APPDATA%/<应用名>/config.json` | 节点元数据、设置；不含密码 |
| 恢复日志 | `%APPDATA%/<应用名>/system-proxy-journal.json` | 修改系统代理前落盘 |
| 日志 | `%LOCALAPPDATA%/<应用名>/logs/` | 滚动日志文件 |

#### 写入策略

- 配置与恢复日志使用“临时文件 + 原子替换”，失败时保留旧文件。
- 配置带 `schema_version`；启动时执行明确的迁移流程，迁移失败不覆盖原文件。
- 恢复日志必须在修改注册表前成功落盘；落盘失败则中止连接。

#### 凭据

- 密码只存 Windows Credential Manager，通过 `keyring` 访问。
- 凭据写入失败时给出明确错误，不回退到明文配置文件。
- SIP002 导出、剪贴板复制由用户显式触发，并提示包含密码。

#### 日志

- 记录生命周期、端口、错误码、耗时；不记录密码、SIP002 userinfo、Authorization 等敏感数据。
- 上游日志接入时避免把节点密码拼接到日志中。
- 不采集遥测，不上传日志。

---

## 7. UI / UX 规划

### 7.1 主窗口布局

- 左侧：节点列表、添加/导入按钮、当前选中节点状态。
- 右侧：选中节点的详情与“延迟测试”入口；未选中时显示引导。
- 底部/顶部固定操作区：连接/断开按钮、本地 SOCKS5/HTTP 地址、系统代理开关、状态与错误提示。
- 连接中/断开中禁用冲突操作，并显示进度状态。
- 设置页：端口、系统代理、绕过列表、探测 URL、启动行为、日志入口。
- 日志页：最近日志列表、级别过滤、打开日志目录；敏感字段已脱敏。

### 7.2 首次启动

- 空状态提示两种入口：“导入 SIP002”与“手动添加节点”。
- 不自动创建无效节点，不弹多步向导。
- 默认设置即可用：SOCKS5 `10808`、HTTP `1080`、连接时设置系统代理（可关闭）。

### 7.3 托盘与窗口行为

- 托盘菜单：显示主窗口、连接/断开、退出。
- 关闭窗口默认隐藏到托盘；托盘不可用时弹确认退出。
- 单实例：第二次启动聚焦已有窗口。
- 连接状态变化时更新托盘提示/图标；具体图标资源在 M0 设计。

### 7.4 字体与视觉

- 内置 OFL 许可中文无衬线字体（如 Noto Sans SC / 思源黑体系列），配置 egui 字体回退。
- 默认使用 egui 深色主题，不进行重度自定义皮肤。
- 所有用户可见文案集中管理；中文优先，为后续英文预留位置。

---

## 8. 安全与隐私

| 领域 | 措施 |
|---|---|
| 本地入口 | 只绑定 `127.0.0.1`；不提供“允许局域网连接” |
| 本地代理风险 | Shadowsocks 本地入口无用户认证，本机其他进程可使用；在文档中明确威胁模型 |
| 凭据 | 系统凭据管理器存储；日志与错误中脱敏；导出时显式提示 |
| 协议 | 只允许 AEAD / 2022；不开放不安全流密码 |
| 网络监听 | 除用户配置的 SS 服务端、探测 URL、后续订阅外，不主动连接其他服务 |
| 系统设置 | 修改前落盘恢复日志；恢复失败不关闭本地引擎；外部修改不覆盖 |
| 供应链 | 提交 `Cargo.lock`；依赖与字体验证许可证；后续引入 `cargo-deny` / 审计 |
| 提权 | v0.1 不需要管理员权限；TUN 的提权助手在 v0.2 单独威胁建模 |

---

## 9. 测试策略

### 9.1 单元测试

- SIP002 导入/导出：AEAD、2022、带标签、URL 编码、非法 base64、缺失字段、不支持插件。
- 配置校验与迁移：端口范围、空字段、版本升级、损坏配置处理。
- 状态机：合法/非法转换、连接失败回滚、断开恢复失败保持连接。
- 系统代理纯逻辑：绕过列表生成、期望值比较、恢复日志判断、外部修改判断。
- 脱敏：日志与错误中不出现密码、URI userinfo。

### 9.2 集成测试

- 在测试中启动本地测试 Shadowsocks 服务端与本地 HTTP 目标服务，不依赖真实外网。
- 覆盖：
  - HTTP 代理请求成功。
  - SOCKS5 CONNECT（域名与 IPv4）成功。
  - 密码错误、服务端不可达、端口占用。
  - 启动 → 停止后端口释放。
  - 快速重复连接/断开无遗留监听与任务。
  - 延迟测试超时与非 2xx 处理。
  - 断开时旧探测结果不会污染新连接状态。

### 9.3 平台测试

- 系统代理的“快照 / 应用 / 恢复 / 外部修改检测”以纯函数或 fake backend 覆盖。
- 真实注册表操作只做需要手动启用的冒烟测试，避免污染开发机与 CI。
- Windows 手工验证清单：
  - 设置与恢复前后逐项对比注册表值。
  - PAC 场景行为。
  - 连接时强制结束进程，再启动客户端恢复。
  - 连接时手动修改系统代理，再断开时提示而非覆盖。

### 9.4 CI

- Windows runner 执行：`cargo fmt --check`、`cargo clippy -- -D warnings`、`cargo test`。
- 集成测试使用本地服务，不依赖外网与真实凭据。
- macOS / Linux 的编译检查等有平台实现后再加入。

---

## 10. 里程碑与任务拆解

> 工期为单人粗估，用于排期参考；每个里程碑以退出条件为准。

| 阶段 | 目标 | 关键任务 | 退出条件 | 估算 |
|---|---|---|---|---|
| M0 技术验证 | 排除高风险集成点 | 嵌入 `shadowsocks-service` local 服务；验证启动、就绪、停止、端口释放、UDP 行为；验证 eframe + tray + 中文字体；写 WinINet 设置/恢复原型并验证 PAC 行为 | 本地 SOCKS5/HTTP 请求成功；停止后端口释放；系统代理可恢复；三处风险有结论 | 2 人日 |
| M1 骨架与核心 | 建立可测试的核心 | workspace、模型、状态机、配置读写、凭据抽象、命令/事件通道 | 状态机与配置迁移单测通过；UI 不依赖具体引擎；`core` 无平台依赖 | 2–3 人日 |
| M2 引擎 | 跑通本地代理生命周期 | 上游配置转换、服务启动/停止、错误映射、延迟测试、feature 裁剪 | 本地测试 SS 服务端端到端通过；失败路径可回滚；反复启停无端口泄漏 | 3–4 人日 |
| M3 系统代理 | 安全设置与恢复系统代理 | `SystemProxy` trait、Windows 实现、快照/恢复日志、PAC 与外部修改处理 | fake backend 测试通过；手动验证真实注册表；异常退出恢复验证 | 2–3 人日 |
| M4 桌面 UI | 可用桌面客户端 | 节点列表/编辑/导入、连接面板、状态与错误、设置、日志、托盘、单实例、开机启动 | 核心路径可完整操作；UI 主线程无阻塞；托盘/单实例行为符合预期 | 4–5 人日 |
| M5 加固与发布 | 可交付的 v0.1 | 脱敏、日志滚动、图标/版本信息、release 构建、便携 zip、使用说明、验收清单 | 验收清单全部通过；发布包不依赖额外运行时；README 完整 | 2–3 人日 |

合计约 **15–20 人日**。安装包（MSI/NSIS）、代码签名可单独作为发布项，不阻塞 v0.1 便携版。

---

## 11. v0.1 验收标准

- [ ] Windows 10/11 x64 可启动，无额外运行时依赖；第二次启动聚焦已有窗口。
- [ ] 能手动添加节点和导入 SIP002；重启后节点、设置、选中项保持。
- [ ] 非法 SIP002、不支持的密码套件、带插件的节点均被拒绝并给出明确提示。
- [ ] 连接后本地 SOCKS5 与 HTTP 入口可用；`curl --socks5-hostname` 与 `curl -x http://` 均能通过测试服务端访问目标。
- [ ] 本地入口只监听 `127.0.0.1`；停止后端口释放。
- [ ] 开启系统代理后浏览器走代理；断开后原设置逐项恢复。
- [ ] 连接状态下强制结束进程，再启动客户端能识别并恢复系统代理；若期间被手动修改，不覆盖并明确提示。
- [ ] 端口冲突、密码错误、服务端不可达、凭据库写入失败均有明确错误，且系统网络设置不残留异常。
- [ ] 连接、断开、快速重复操作期间 UI 保持响应；状态与错误展示准确。
- [ ] 延迟测试成功/失败/超时均不导致自动断开，过期结果不污染新状态。
- [ ] 配置、日志、错误信息中不出现明文密码。
- [ ] 发布包包含中文字体、图标、许可证与使用说明。

---

## 12. 风险与应对

| 风险 | 影响 | 应对 |
|---|---|---|
| `shadowsocks-service` 本地服务公开 API、取消和端口释放行为不完全符合预期 | 连接生命周期不可靠，端口泄漏 | M0 优先验证；所有上游类型封装在 `engine` crate；必要时再评估子进程方案 |
| 系统代理恢复失败或崩溃残留导致断网 | 用户网络不可用，信任受损 | 先写恢复日志再改注册表；恢复优先于停引擎；启动时比对后恢复；不覆盖外部修改 |
| PAC / WinHTTP 导致“设置成功但部分应用不生效” | 用户误以为代理全局生效 | PAC 纳入 M0 验证；UI 明确适用范围；TUN 作为完整解决方案后续实现 |
| `tray-icon` 与 eframe 事件循环集成问题 | 托盘功能延期或事件循环异常 | M0 做最小原型；不通过则托盘降级为 P1，不阻塞核心功能 |
| Windows GPU / 远程桌面渲染兼容性 | 界面黑屏或崩溃 | 默认 glow；保留切换 wgpu 的余地；目标环境冒烟测试 |
| 中文字体体积与授权 | 包体增大或合规问题 | 选择 OFL 字体并附带许可证；必要时子集化但保留常用汉字 |
| TUN 需要管理员权限，涉及 DNS / 路由清理 | 权限过大、网络残留 | 独立 v0.2 设计：提权助手、清理日志、失败恢复；不混入 v0.1 |
| 本地代理无鉴权 | 本机任意进程可使用 | 只绑定回环地址；不提供局域网共享；文档说明威胁模型 |
| 真实注册表测试污染开发环境 | 开发机断网 | 使用 fake backend 自动化测试；真实注册表测试仅手动启用并带恢复 |
| 上游依赖升级引入行为变化 | 连接或审计回归 | 锁定版本与 `Cargo.lock`；升级时跑完整验收清单 |

---

## 13. 后续演进

### 13.1 功能路线

1. **v0.2：TUN / 规则模式**
   - 基于 `local-tun` / WinTun 做验证。
   - 管理员权限方案：独立提权助手或服务模式，单独做威胁建模。
   - 路由、DNS、网卡清理日志与失败恢复。
2. **v0.3：macOS 平台支持（已实现）**
   - `SystemProxy` → `/usr/sbin/networksetup` 管理所有网络服务的 HTTP/HTTPS 代理、自动代理配置、自动发现与绕过域名。
   - `SecretStore` → Keychain；`Autostart` → `~/Library/LaunchAgents/com.ss-client.app.plist`；单实例 → 临时目录文件锁 + Unix Socket。
   - `core`、`engine`、UI 基本未改动，仅去除 Windows 专属文案。
3. **后续：订阅与插件**
   - SIP008 订阅、更新与失败回退。
   - 插件进程生命周期与配置透传。
   - 自动更新（需签名与发布流程配合）。
4. **跨平台与发布工程**
   - Linux：优先 TUN；`SecretStore` → Secret Service；`Autostart` → XDG autostart。
   - 安装包（含 macOS `.app` / 代码签名 / 公证）、升级迁移、崩溃恢复演练。

### 13.2 平台扩展映射

| 能力 | Windows（v0.1） | macOS（v0.3） | Linux（后续） |
|---|---|---|---|
| 系统代理 | WinINet 注册表 + 刷新 API | `networksetup`（SystemConfiguration） | 以 TUN 为主 |
| 凭据存储 | Credential Manager | Keychain | Secret Service |
| 开机启动 | 当前用户 `Run` 注册表项 | LaunchAgent | XDG autostart |
| 单实例 | 命名互斥量 + 事件 | 文件锁 + Unix Socket | 后续实现 |
| 全局代理 | v0.2 TUN | 后续 TUN / 系统扩展评估 | 后续 TUN |

---

## 14. 待决事项

以下事项在 M0 中通过原型验证并记录结论（ADR），不在 M0 前凭猜测定死：

- `shadowsocks-service` 1.25.x 本地服务的公开 API、启动就绪判断、取消方式、端口释放与 UDP 行为。
- Windows PAC（`AutoConfigURL`）与手动代理的优先级及安全处理方式：提示用户关闭，或临时禁用并恢复（v0.1 手动模式拒绝并提示；v0.2 新增 PAC 模式临时替换并恢复）。
- `tray-icon` 与当前 eframe / winit 版本的集成方式与事件循环行为。
- 默认渲染器在目标 Windows 环境（含远程桌面）下的兼容性。
- 系统代理快照需要包含的完整值集合（`ProxyEnable`、`ProxyServer`、`ProxyOverride`、`AutoConfigURL`、`AutoDetect` 等）。
- 中文字体选型与是否子集化。
- 发布包格式：便携 zip 为 v0.1 必需，安装包与签名作为后续独立项。

---

## 15. 下一步

先执行 **M0 技术验证**，暂不展开完整 UI 页面：

1. 验证上游本地服务嵌入与生命周期。
2. 验证 eframe + tray + 中文字体。
3. 验证 WinINet 系统代理设置、恢复与异常退出恢复。
4. 记录 M0 结论，再进入 M1。

---

## 16. v0.1 实现记录

v0.1 已按本规划落地，工作区版本为 `0.1.0`。主要实现与 M0 结论如下。

### 16.1 代码结构

| 路径 | 内容 |
|---|---|
| `apps/desktop` | `ss-client` 可执行程序：egui 界面、托盘、Controller actor、日志与路径 |
| `crates/core` | 节点/设置模型与校验、配置原子写入、恢复日志存储、平台 trait、命令与快照类型 |
| `crates/engine` | `shadowsocks-service` 本地 SOCKS5/HTTP 服务适配、SIP002 解析/导出、延迟探测 |
| `crates/platform` | Windows WinINet 系统代理、Credential Manager、开机启动、单实例 |
| `assets` | 内置 Noto Sans SC 字体与 OFL 许可证 |

### 16.2 M0 结论

- 上游本地服务：`shadowsocks-service 1.25.0` 的 `local::Server::new` 在构建时即绑定监听端口，`Server::run` 运行后可通过中止任务释放端口。v0.1 直接嵌入进程内，不启动 `sslocal` 子进程。
- 上游 feature：`local-http` 在 1.25.0 下需要配套启用 `local-http-rustls`（或 native-tls）才能编译，实际启用 `local`、`local-http`、`local-http-rustls`、`aead-cipher`、`aead-cipher-2022`。
- Windows 构建：`shadowsocks-crypto` 通过 `aws-lc-sys` 编译；对其启用 `prebuilt-nasm` feature，使用随 crate 提供的 NASM 目标文件，构建机无需安装 NASM。
- Windows 运行时：`.cargo/config.toml` 对 `x86_64-pc-windows-msvc` 启用 `-crt-static`，发布 exe 动态链接 MSVC CRT；运行发布版需要 Microsoft Visual C++ 2015–2022 Redistributable x64。
- Windows 资源：`apps/desktop/build.rs` 使用 `winresource` 写入多分辨率图标与 `0.1.0` 版本信息。
- GUI：`eframe 0.38.1`，选用 `glow` 渲染器；禁用系统字体按需加载，改为内置 Noto Sans SC（OFL 1.1）并在启动时注册到 egui 字体族；强制深色主题。
- 托盘：`tray-icon 0.28.0` 在 eframe 事件循环线程创建，`App::logic` 轮询托盘/菜单事件。
- 系统代理：操作当前用户 `Internet Settings`；快照覆盖 `ProxyEnable`、`ProxyServer`、`ProxyOverride`、`AutoConfigURL`、`AutoDetect`。
- PAC 处理：检测到 `AutoConfigURL` 时拒绝自动应用系统代理并提示用户，不静默禁用 PAC。
- 外部修改检测：逐个比较全部受管注册表值（而不是只比较写入的三项）；被外部修改的项不覆盖并提示，本客户端写入且未被修改的项仍按快照恢复。
- 恢复日志：保存在 `%APPDATA%\SsClient\system-proxy-journal.json`，在修改注册表前落盘；加载时拒绝未知注册表项与缺少必要项的快照。

### 16.3 实现阶段状态

| 阶段 | 状态 | 说明 |
|---|---|---|
| M0 技术验证 | 完成 | 上游生命周期、eframe/tray、WinINet 原型均已并入正式实现 |
| M1 骨架与核心 | 完成 | workspace、core 模型/状态/存储、平台 trait、命令事件通道 |
| M2 引擎 | 完成 | 本地代理、SIP002、延迟探测、错误映射；端到端测试通过 |
| M3 系统代理 | 完成 | 快照/应用/恢复/日志/外部修改/PAC 处理；后端逻辑单测通过 |
| M4 桌面 UI | 完成 | 节点管理、导入导出、连接状态、设置、日志、托盘、单实例、开机启动 |
| M5 加固与发布 | 完成 | 内置字体、日志脱敏、README、发布构建、便携 zip |

### 16.4 自动化测试

- `crates/core`：配置与设置校验、配置原子读写/版本检查、恢复日志往返、命令调试输出脱敏。
- `crates/engine`：本地测试 SS 服务端 + HTTP 源；HTTP/SOCKS5 代理、延迟探测、错误密码、端口冲突、重复启停端口释放、SIP002 往返（含 2022）与插件/流密码拒绝。
- `crates/platform`：内存注册表后端下系统代理快照、应用、恢复、PAC 拒绝、外部修改（含 AutoDetect）检测、快照校验。
- `apps/desktop`：Controller 集成测试（内存模拟凭据/系统代理 + 本地测试 SS 服务端）：初始快照、节点与凭据保存/失败、启动恢复、外部修改保护、连接/断开恢复、应用失败回滚、恢复失败重试、退出失败重试、导入导出删除、探测失败不断开。

手工验收说明：

- 真实 WinINet 注册表写入/恢复会修改当前用户的系统代理，自动化测试默认使用内存注册表后端，避免污染开发机。需要在关闭 PAC 的交互式 Windows 会话中按第 11 节逐项手动验证。
- 已完成的界面冒烟：release 构建启动、深色主题与中文字体渲染、设置页/添加节点页渲染、关闭到托盘、第二次启动唤醒已有窗口、单实例进程退出。
- 当前开发机已配置 PAC（`AutoConfigURL`），因此按设计拒绝自动应用系统代理；这属于预期的保护行为。

### 16.5 与规划草案的差异

- 未捆绑外部插件与 TUN：与规划一致，属于后续版本。
- 中文字体采用 Noto Sans SC variable font（约 17 MB）直接内嵌，未做子集化；以包体换取完整字形覆盖，后续可评估子集化。
- 未提供 Windows 安装包与代码签名，v0.1 提供便携 zip。

---

## 17. v0.2 实现记录：PAC 系统代理模式

v0.2 在 v0.1 系统代理基础上新增 PAC 模式并设为默认，工作区版本为 `0.2.0`。

### 17.1 设计

- 设置新增 `system_proxy_mode: pac | manual`（默认 `pac`）与 `pac_whitelist: Vec<String>`（默认空）；保留 `auto_system_proxy` 开关。旧配置缺少字段时按默认值处理，无需迁移配置版本。
- PAC 模式仅支持白名单：命中规则返回 `PROXY 127.0.0.1:<http_port>`，其余返回 `DIRECT`。PAC 脚本由 `crates/engine` 生成：`<local>` 映射为 `isPlainHostName(host)`，其余规则用 `shExpMatch`（小写匹配并做 JS 字符串转义）。
- 设置页白名单采用与手动代理绕过列表相同的多行文本框（分号或换行分隔，保存时去空项、去重并规范化）。延迟测试地址的主机（`probe_host(probe_url)`）在生成 PAC 时始终作为第一条规则加入，不计入用户编辑的 `pac_whitelist`，UI 以只读行展示并标注“自动包含且不可删除”。
- 探测 URL 变更纳入连接相关设置变更检测，提醒下次连接生效。
- 本地 PAC 服务只监听 `127.0.0.1` 的临时端口，路径 `/proxy.pac`，返回 `application/x-ns-proxy-autoconfig`；随连接启动，在断开、连接失败回滚、引擎异常退出与程序退出时停止。
- Windows PAC 模式写入 `AutoConfigURL=http://127.0.0.1:<pac_port>/proxy.pac` 与 `AutoDetect=0`，同时把 `ProxyEnable` / `ProxyServer` / `ProxyOverride` 指向本地代理，作为不读取 PAC 应用的兼容回退；系统原有 PAC 与手动代理设置会在连接期间被临时替换，断开时依据快照精确恢复。
- 手动代理模式保持 v0.1 行为：检测到系统已配置 PAC 时拒绝自动应用并提示。

### 17.2 已知限制

- PAC 服务随进程存活；若进程异常退出，`AutoConfigURL` 会指向已关闭的本地端口，直到下次启动根据恢复日志还原（与 v0.1 本地代理端口行为一致）。
- 仅影响读取 WinINet 系统代理/PAC 设置的应用，不等同于 TUN 全局代理。

---

## 18. v0.3 实现记录：macOS 平台支持

v0.3 在工作区版本 `0.3.0` 中新增 macOS 平台实现，Windows 行为保持不变；原规划的订阅与插件顺延到后续版本。

### 18.1 平台能力映射

| 能力 | 实现 |
|---|---|
| 系统代理 | `crates/platform/src/system_proxy/macos.rs`：`MacosSystemProxy` + `NetworksetupBackend`，调用 `/usr/sbin/networksetup` 读写每个网络服务的代理设置；抽象 `MacosProxyBackend` 供内存后端单测。 |
| 凭据存储 | `keyring` 启用 `apple-native` feature，与 Windows 共用 `KeyringSecretStore`（macOS 写入 Keychain，服务名 `ss-client`）。 |
| 开机启动 | `MacosAutostart` 写入 `~/Library/LaunchAgents/com.ss-client.app.plist`（`RunAtLoad=true`，原子写入）；关闭时删除 plist。 |
| 单实例 | `SingleInstance`：临时目录文件锁（`File::try_lock`，进程退出自动释放）决定首选实例，Unix Socket 通知首个实例显示窗口；崩溃残留的 Socket 会在重新获锁后清理。 |
| 路径 | `~/Library/Application Support/SsClient/config.json`、`system-proxy-journal.json`、`logs/ss-client.log.*`。 |
| 平台能力 | `capabilities()` 在 Windows 与 macOS 返回 `system_proxy = true, autostart = true`；Linux 等平台继续返回 `Unsupported*`。 |

### 18.2 macOS 系统代理设计

- 快照按网络服务（`networksetup -listallnetworkservices`，去除禁用服务的 `*` 前缀）保存：`web_proxy`、`secure_web_proxy`（启用、服务器、端口）、`auto_proxy`（启用、URL）、`auto_discovery`、`bypass_domains`。
- 快照 JSON 使用 `#[serde(deny_unknown_fields)]` 且拒绝非法服务名（空名称、以 `-` 开头、包含换行/控制字符）和非法代理参数（以 `-` 开头或含控制字符），避免恢复日志注入任意命令参数。
- 手动模式：为所有网络服务写入 HTTP/HTTPS 代理 `127.0.0.1:<http_port>`、绕过域名，保留原有自动代理配置与自动发现；若任一服务已启用非空 PAC URL，拒绝应用并提示。
- PAC 模式：写入本地 PAC URL（校验为 `http://127.0.0.1:...`）、HTTP/HTTPS 代理回退、绕过域名并关闭自动发现；自动代理配置最后写入，确保其他字段就绪后再激活 PAC。
- 应用失败时尽力回滚到应用前快照；恢复时逐个字段写入，单字段失败后仍继续恢复其余字段，最后统一通知；`restore_unless_modified` 按字段比较当前值、应用值与原始值，只恢复未被外部修改的字段并报告外部变更。
- `networksetup` 限制：`-setwebproxy` 接受空服务器与端口 0，可以精确清除禁用代理的旧值；但 `-setautoproxyurl` 不接受空 URL，因此原始没有 PAC URL 时只能关闭自动代理开关，残留 URL 文本保持禁用状态，不影响后续手动模式使用。

### 18.3 其他 macOS 适配

- `apps/desktop/src/main.rs` 的 `windows_subsystem` 属性仅对 Windows 目标启用。
- 设置页与状态文案去除 Windows / WinINet / 凭据管理器专属措辞，改为跨平台描述（“系统代理”“系统凭据库”“登录系统后自动启动”）。
- 单实例唤醒沿用 `SingleInstance::poll_activate()`，与 Windows 事件轮询同一事件循环路径。
- `apps/desktop/src/logging.rs` 中一处旧的时间戳断言更新为当前 `%Y-%m-%d %H:%M:%S` 输出格式，使 macOS 全量测试通过。
- 新增 `scripts/package-macos.sh`：从 `assets/ss-client.ico` 生成 `AppIcon.icns`，组装 `SS Client.app`（含 `Info.plist`、许可证与 README），执行 ad-hoc 签名，生成带 `/Applications` 快捷方式的 DMG 并验证挂载与签名。

### 18.4 自动化测试与验证

- `crates/platform`（macOS）：内存后端覆盖手动 / PAC 应用与精确恢复、PAC 拒绝、PAC 替换、无原始 PAC 时的恢复限制、多服务应用与失败回滚、外部修改保护、零端口与非法 PAC URL 拒绝、快照校验、`networksetup` 输出解析；LaunchAgent plist 生成 / 转义 / 读写；单实例锁与唤醒。
- 在 macOS 上以真实 `networksetup` 执行手动模式应用 / 恢复验证：快照、应用、恢复后与原始快照一致（测试后已恢复本机代理）。
- `cargo clippy --workspace --all-targets -- -D warnings` 与 `cargo fmt --check` 通过；`crates/core`、`crates/engine`、`apps/desktop` 的测试在 macOS 全部通过。

### 18.5 已知限制

- 提供 `.app` 与 DMG 本地安装包（ad-hoc 签名），尚未提供 Developer ID 代码签名与公证；直接从网络分发时需由用户手动放行或后续补齐签名。
- 未管理 macOS 的 SOCKS 系统代理，仅管理 HTTP / HTTPS / PAC / 自动发现 / 绕过域名。
- 未实现 macOS 下 PAC URL 文本的清空（见 18.2 说明）。
- 不修改 macOS 系统层面的 DNS 或 TUN 路由，仍只影响读取系统代理设置的应用。
