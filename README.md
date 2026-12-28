# 星奈小筑 / Hoshina Studio (Cross-Platform Pure-Rust Edition)

全栈纯 Rust 跨平台桌面与移动端应用，彻底告别外部 `mihomo` / `frpc` 二进制进程与浏览器 Web 容器：

- **跨平台原生界面**：[nsh.dev](https://nsh.dev)（macOS AppKit / Windows Win32 / Linux GTK 4 / Android 原生视图），进程内直嵌 Rust 核心（`ext/hoshina-native`），也支持连接远端无头 `hoshina-daemon`。
- **代理核心**：内嵌 `meow-rs v0.33.3`（Clash YAML、混合代理入站、策略组切换与持久化、真实测速、活动连接、流量统计、日志）。
- **P2P 直连 + FRP 自动回退（默认关闭，按需开启）**：内嵌 `easytier v2.7.2`（`no_tun = true`、`use_smoltcp = true`、`bind_device = false`）与 `nfrp-common v0.7.11`（Rust-Frp v1/v2），配合内置 **智能双通道切换**（P2P 优先 → 不可达自动切 NFrp → 恢复自动切回）。整套 P2P/FRP 套件与桥接端口**默认关闭**，需在 VPN 页手动开启「开启 P2P / FRP 穿透套件」（关闭时自动停止相关隧道与桥接监听）。
- **星笺工坊与 AI 助手**：完整迁移 6 大页面——星奈 VPN/P2P/NFrp、远星来信（外部订阅源）、星笺订阅（内部发布与历史版本）、配置编辑器（进程内 Boa JS 沙箱）、AI 助手 / MCP（原生剪贴板一键复制）、小筑设置。
- **全平台操作系统适配（参考 Clash Verge Rev 桌面端 + FlClash Android）**：
  - **桌面系统代理**：macOS `networksetup`、Windows 注册表 + WinINet 实时刷新、Linux GNOME (`gsettings`) / KDE (`kwriteconfig6`/`kwriteconfig5` + D-Bus)，停止内核或退出应用时自动还原，无头 Linux 自动提供终端 `export http_proxy=...` 一键复制。
  - **桌面托盘 / 单实例 / 开机自启**：原生系统托盘菜单（切换系统代理、Rule/Global/Direct 模式、启停内核、显示/退出）、关闭窗口最小化到托盘、单实例防重开（`singleInstance: true`）、LaunchAgents / `HKCU\...\Run` / XDG `.desktop` 开机自启。
  - **TUN 与服务模式提权**：自动检测 Linux `CAP_NET_ADMIN` / macOS root / Windows 管理员 + `wintun.dll`，内置一键复制的 Linux `setcap`/`systemd`、macOS `LaunchDaemon`、Windows `sc.exe` 服务安装脚本。
  - **Android 宿主层（`android/`）**：参考 FlClash 提供无 Root `HoshinaVpnService`（分应用代理 `all`/`bypass`/`allow`、排除自身防环路、API 33+ 绕过局域网、MTU 9000 / DNS、常驻通知）、下拉控制中心快捷磁贴 `HoshinaTileService`、原生返回键 `BackHandler` 与触感反馈 `Haptics`。

## 目录结构

```text
hoshina/
├── crates/
│   ├── hoshina-core/       # 完整纯 Rust 核心（meow-rs + EasyTier + NFrp + Failover + platform OS 适配 + SQLite + Boa + MCP + Axum API）
│   └── hoshina-daemon/     # 轻量无头服务端 / 内网出口节点 CLI（适合家用 Linux / NAS / Docker）
├── android/                # FlClash 风格 Android 宿主层（HoshinaVpnService + HoshinaTileService + MainActivity + Manifest）
├── app/                    # NSH 跨平台原生应用（macOS arm64 / Windows amd64 / Linux amd64 / Android）
│   ├── ext/hoshina-native/ # NSH Rust 原生模块（将 hoshina-core 嵌入应用进程内）
│   ├── src/pages/          # 6 个完整页面（Vpn / Sources / Publications / Editor / Mcp / Settings）
│   ├── App.tsx             # 桌面侧边栏 + Android 底部导航自适应主壳
│   └── App.test.tsx        # 无头 E2E 测试
├── cmake/android-arm64.cmake
└── .github/workflows/      # 四平台 CI 与发版流水线
```

## 本地开发与构建

### 1. 运行核心测试与无头 Linux / Docker 部署

#### Docker Compose 一键部署（推荐，支持 `linux/amd64` 与 `linux/arm64`）

```bash
docker compose up -d
# 验证健康状态
curl http://127.0.0.1:3001/api/health
```

或直接拉取 GitHub Container Registry（GHCR）多架构镜像运行：

```bash
docker run -d --name hoshina-daemon \
  --restart unless-stopped \
  -p 3001:3001 \
  -p 7890:7890 \
  -v hoshina-data:/data \
  ghcr.io/aidever/hoshina-studio-daemon:latest
```

> 如需在容器里开启 EasyTier P2P 套件，额外映射 `-p 11010:11010/tcp -p 11010:11010/udp` 并在界面/API 中打开 `enable_tunnel_suite` 即可（无需 `--privileged` 或 `NET_ADMIN`）。

#### 本地源码运行无头服务端

```bash
cargo test --workspace
BIND_ADDR=0.0.0.0:3001 DATABASE_URL=sqlite://hoshina.db cargo run --release -p hoshina-daemon
```

### 2. 校验与运行跨平台 NSH 应用

```bash
cd app
HOSHINA_IN_MEMORY=1 nsh check
HOSHINA_IN_MEMORY=1 nsh test
nsh run --target macos   # 或 windows / linux / android
```

### 3. 四平台打包

- **macOS arm64**：`cd app && nsh package --target macos --arch arm64 --sign -`
- **Windows amd64**：`cd app && nsh package --target windows`
- **Linux amd64**：`cd app && nsh package --target linux`
- **Android arm64-v8a**：
  ```bash
  export ANDROID_NDK_HOME=/opt/android-sdk/ndk/27.2.12479018
  export ANDROID_SDK_ROOT=/opt/android-sdk
  NDK="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
  CC_aarch64_linux_android="$NDK/aarch64-linux-android26-clang" \
  CXX_aarch64_linux_android="$NDK/aarch64-linux-android26-clang++" \
  AR_aarch64_linux_android="$NDK/llvm-ar" \
  CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$NDK/aarch64-linux-android26-clang" \
  CMAKE_TOOLCHAIN_FILE_aarch64_linux_android="$PWD/cmake/android-arm64.cmake" \
  nsh package app --target android --abi arm64-v8a
  ```

> **Android 适配说明**：`android/` 目录提供了完整的 `HoshinaVpnService`（无 Root 分应用代理 + 自身包名防环路 + 局域网绕过 + 常驻通知）和 `HoshinaTileService`（下拉控制中心快捷磁贴），与 Rust 侧 `GET/PUT /api/platform/android/config` 及 `AndroidVpnBridge`（`attach_tun_fd` / `register_protect_callback`）联动；若仅作本地混合代理或 P2P/NFrp 节点运行，内嵌 `meow-rs` + `easytier (no_tun=true)` 也可免 Root 直接启动。
