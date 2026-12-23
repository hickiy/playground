# SS Client

基于 `shadowsocks-rust` 与 `egui` 的跨平台代理客户端。

当前版本 **v0.3** 支持 Windows 10/11 x64 与 macOS，完成本地 SOCKS5 / HTTP 代理、系统代理安全切换（默认 PAC 模式，可选手动模式）、节点管理、凭据保护、开机启动、单实例、延迟探测、托盘与日志。Linux 与 TUN 模式留待后续版本。

规划文档见 [docs/PLAN.md](docs/PLAN.md)。

## 功能

- 手动新增、编辑、删除节点。
- SIP002 URI 导入 / 导出（导出会复制包含密码的 URI）。
- 支持 Shadowsocks AEAD 与 2022 密码套件，拒绝不安全的流密码。
- 在 `127.0.0.1` 启动 SOCKS5（默认 `10808`）与 HTTP（默认 `1080`）本地代理。
- 连接时按需设置系统代理（Windows WinINet / macOS 网络服务），断开 / 退出时精确恢复原设置。
- 系统代理支持 PAC 模式（默认）与手动代理模式：PAC 模式在连接期间通过 `127.0.0.1` 临时端口提供本地 PAC 脚本，Windows 写入 `AutoConfigURL`，macOS 写入自动代理配置（AutoProxy URL），同时设置 HTTP/HTTPS 代理作为回退。
- PAC 白名单规则：仅命中规则的域名走代理，其余直连；支持通配符（如 `*.example.com`、`192.168.*`）与 `<local>`。设置页使用与手动代理绕过列表相同的多行文本框编辑，延迟测试地址的主机自动加入白名单且不可删除。
- 系统代理恢复日志：进程异常退出后，下次启动自动识别并恢复；被外部修改的项不覆盖，其余项仍按快照恢复。
- 密码保存到系统凭据库（Windows Credential Manager / macOS Keychain），不写入配置文件。
- 延迟探测、日志查看、托盘、关闭到托盘、单实例、开机启动（Windows `Run` 注册表项 / macOS LaunchAgent）。

### v0.3 变更

- 新增 macOS 平台实现：`networksetup` 管理系统代理（所有网络服务的 HTTP/HTTPS 代理、自动代理配置、自动发现与绕过域名）、Keychain 凭据存储、LaunchAgent 开机启动、文件锁 + Unix Socket 单实例唤醒。
- macOS 系统代理同样支持 PAC（默认）与手动模式，并保留快照 / 恢复日志 / 外部修改保护 / 失败回滚逻辑。
- UI 文案去除 Windows 专属措辞。
- 新增 `scripts/package-macos.sh`：生成 `SS Client.app`、`AppIcon.icns` 与 DMG 安装镜像。
- workspace 版本升至 `0.3.0`；原规划的订阅与插件顺延。

### v0.2 变更

- 新增 PAC 系统代理模式并设为默认：临时替换系统原有 PAC（`AutoConfigURL`），断开或退出时按快照恢复。
- PAC 模式仅保留白名单规则，使用与手动代理一致的多行文本输入；延迟测试地址主机自动纳入白名单且不可删除。
- 手动代理模式保留，检测到系统已配置 PAC 时仍拒绝自动应用并提示。
- workspace 版本升至 `0.2.0`。

### v0.1 明确不包含

- TUN / 全局虚拟网卡模式、按应用分流、规则引擎、DNS 劫持。
- 订阅（SIP008）、自动更新。
- `v2ray-plugin`、`obfs-local` 等插件。
- WinHTTP 代理、Windows 服务模式。
- Linux 平台实现、Windows / macOS 安装包与代码签名（macOS 平台功能已在 v0.3 支持）。

> 系统代理只影响读取系统代理设置的应用（Windows 上的 WinINet 应用、macOS 上的系统网络代理应用），不等同于全局代理，也不会修改 WinHTTP 设置。

## 技术栈

- Rust 2024 edition，最低 Rust 1.95（`rust-toolchain.toml` 使用 stable，`Cargo.lock` 锁定依赖）。
- `shadowsocks-service` 1.25.0：进程内本地 SOCKS5 / HTTP 服务，启用 `local-http-rustls` 与 AEAD / 2022。
- `eframe` / `egui` 0.38.1：glow 渲染器，内置 Noto Sans SC 字体。
- `tokio`：后台 Controller actor、本地代理与探测任务。
- `tray-icon`：系统托盘。
- `keyring`：系统凭据库（Windows Credential Manager / macOS Keychain，启用 `windows-native` 与 `apple-native`）。
- `winreg` + `windows-sys`：Windows WinINet 系统代理与单实例（仅 Windows 目标依赖）。
- macOS 平台：`/usr/sbin/networksetup` 读写系统代理；Keychain 凭据存储；`~/Library/LaunchAgents/com.ss-client.app.plist` 开机启动；临时目录文件锁 + Unix Socket 单实例。
- `aws-lc-sys` 启用 `prebuilt-nasm`：Windows 构建不要求本机安装 NASM。
- `.cargo/config.toml` 对 `x86_64-pc-windows-msvc` 启用 `-crt-static`，发布 exe 动态链接 MSVC CRT；运行发布版需要安装 Microsoft Visual C++ 2015–2022 Redistributable x64。
- `apps/desktop/build.rs` + `winresource`：Windows 目标将图标与文件版本信息写入 exe。

## 目录结构

```text
apps/desktop/      桌面入口、egui UI、托盘、Controller actor、日志
crates/core/       领域模型、校验、配置/恢复日志存储、平台 trait、命令/事件
crates/engine/     shadowsocks-service 适配、SIP002 解析导出、延迟探测
crates/platform/   Windows / macOS 系统代理、凭据存储、开机启动、单实例
assets/            内置字体与许可证
docs/              规划文档
```

## 构建与测试

环境要求：

- Windows 10/11 x64：Rust 1.95 或更新版本（MSVC 工具链）；运行发布版需要 Microsoft Visual C++ 2015–2022 Redistributable x64。
- macOS：Rust 1.95 或更新版本；使用系统自带 `/usr/sbin/networksetup`，需要 Keychain 访问权限。

```sh
# 开发构建
cargo build

# 运行
cargo run --release -p ss-client

# 发布构建
cargo build --release -p ss-client

# 代码检查与测试
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

上述命令在 Windows / macOS 终端中通用（macOS 使用 `sh` / `zsh` 语法即可）。发布二进制分别位于 `target\release\ss-client.exe`（Windows）与 `target/release/ss-client`（macOS）。便携发布包包含二进制、`README.md`、`LICENSE` 与字体许可证 `licenses/OFL-NotoSansSC.txt`；macOS 提供 `.app` 与 DMG 打包脚本（ad-hoc 签名），尚未提供 Developer ID 签名与公证。

### macOS 安装包

在 macOS 上执行：

```sh
./scripts/package-macos.sh
```

脚本会构建 release 二进制、生成 `AppIcon.icns` 与带版本信息的 `SS Client.app`、进行 ad-hoc 签名，并生成 DMG 安装镜像（内含 `SS Client.app` 与指向 `/Applications` 的快捷方式），最后验证镜像可挂载且签名有效。产物位于 `dist/`：

- `dist/SS Client.app`：可直接复制到 `/Applications`。
- `dist/ss-client-<版本>-macos-<架构>.dmg`：打开后将 `SS Client.app` 拖入“应用程序”即可安装。

可通过 `MACOS_TARGET=aarch64-apple-darwin`、`MACOS_ARCH=arm64` 显式指定构建目标与命名；`SKIP_BUILD=1` 可复用已有 release 二进制。

## 使用

1. 启动 `ss-client`，在空状态页点击“添加节点”或“导入 SIP002”。
2. 选择节点后点击右上角“连接”。
3. 连接成功后，本地代理监听 `127.0.0.1:10808`（SOCKS5）与 `127.0.0.1:1080`（HTTP）；默认以 PAC 模式设置系统代理（Windows 写入 `AutoConfigURL`，macOS 写入自动代理配置），可在设置页切换为手动代理模式或关闭自动设置。
4. 断开连接或退出程序时恢复原系统代理设置。

### 数据与日志路径

| 内容 | Windows | macOS |
|---|---|---|
| 配置 | `%APPDATA%\SsClient\config.json` | `~/Library/Application Support/SsClient/config.json` |
| 系统代理恢复日志 | `%APPDATA%\SsClient\system-proxy-journal.json` | `~/Library/Application Support/SsClient/system-proxy-journal.json` |
| 日志 | `%LOCALAPPDATA%\SsClient\logs\ss-client.log.*` | `~/Library/Application Support/SsClient/logs/ss-client.log.*` |
| 节点密码 | Windows 凭据管理器（服务名 `ss-client`） | macOS Keychain（服务名 `ss-client`） |
| 开机启动 | 当前用户 `Run` 注册表项 | `~/Library/LaunchAgents/com.ss-client.app.plist` |

## 安全说明

- 本地 SOCKS5 / HTTP 入口只绑定 `127.0.0.1`，不提供局域网共享；本地入口本身无用户认证，本机其他进程可以使用该代理。
- 仅允许 AEAD 与 2022 密码套件，不支持已被证明不安全的流密码。
- 密码不写入配置、日志与错误提示；调试输出对相关命令做脱敏。
- Windows 系统代理快照包含 `ProxyEnable`、`ProxyServer`、`ProxyOverride`、`AutoConfigURL`、`AutoDetect`。
- macOS 系统代理快照按网络服务包含 Web Proxy（HTTP）、Secure Web Proxy（HTTPS）、Auto Proxy URL、Auto Discovery、Bypass Domains；通过 `networksetup` 读写并覆盖所有网络服务。
- PAC 模式会临时替换系统自动代理配置（Windows `AutoConfigURL` / macOS AutoProxy URL），同时把 HTTP/HTTPS 代理指向本地代理（兼容不读取 PAC 的应用），并关闭自动发现；断开时按快照精确恢复原有 PAC 与手动代理设置。手动代理模式检测到系统已启用 PAC 时拒绝自动应用并提示。
- 本地 PAC 服务只监听 `127.0.0.1` 临时端口，只返回由白名单规则生成的 PAC 脚本，不包含凭据；连接断开或程序退出时停止。
- 修改系统代理前先写入恢复日志；恢复失败时保持本地代理运行并允许重试，避免系统代理指向已关闭端口。
- 外部手动修改系统代理后，断开连接不会覆盖被修改的项，只给出提示并清理恢复日志；本客户端写入且未被修改的项仍按快照恢复，避免本地 PAC 地址残留。
- 不符合约束的恢复日志（Windows 未知注册表项 / macOS 未知字段或无效网络服务名，或缺少必要项）会被拒绝，不会写入任意系统代理配置。
- macOS 下 `networksetup -setautoproxyurl` 不接受空 URL，恢复没有 PAC URL 的原始状态时只能关闭自动代理开关，残留的 URL 文本不生效。

## 测试覆盖

- `crates/core`：节点与设置校验、绕过列表、配置原子写入与版本检查、旧配置 PAC 模式默认值兼容、恢复日志往返、命令调试脱敏。
- `crates/engine`：本地测试 Shadowsocks 服务端 + 本地 HTTP 源的端到端测试，覆盖 HTTP / SOCKS5 代理、延迟探测、密码错误、端口占用、重复启停端口释放、SIP002 往返与插件拒绝；PAC 白名单脚本生成、空规则回退、转义、本地 PAC 服务与端口释放。
- `crates/platform`：Windows 内存注册表后端下系统代理快照 / 应用 / 恢复、PAC 模式替换与恢复、手动模式 PAC 拒绝、外部修改检测、恢复日志校验；macOS 内存后端下同样的系统代理流程与失败回滚、`networksetup` 输出解析、LaunchAgent plist 生成与单实例锁 / 唤醒。
- `apps/desktop`：Controller 集成测试（模拟系统代理与凭据库 + 本地测试 Shadowsocks 服务端），覆盖启动快照、节点保存与凭据失败、启动恢复、外部修改保护、连接 / 断开、默认 PAC 模式连接与恢复、PAC 白名单模式、系统代理应用失败回滚、恢复失败重试、退出失败重试。

## 许可证

项目代码使用 [MIT License](LICENSE)。

内置字体 Noto Sans SC 使用 SIL Open Font License 1.1，见 [assets/OFL-NotoSansSC.txt](assets/OFL-NotoSansSC.txt)。其他依赖的许可证以其各自 crate 为准。
