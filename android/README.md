# Hoshina Studio — Android Host Layer (FlClash-Style Adaptation)

本目录提供 Android 平台特有的系统宿主层（参考 **FlClash** 的 Android 适配方案），用于在无 Root 条件下将内嵌纯 Rust 内核（`hoshina-core`）接入 Android 系统网络栈。

## 包含组件

| 文件 | 作用 |
| --- | --- |
| `app/src/main/AndroidManifest.xml` | 声明 `BIND_VPN_SERVICE`、`FOREGROUND_SERVICE_SPECIAL_USE`、`POST_NOTIFICATIONS`、`QUERY_ALL_PACKAGES`、`BIND_QUICK_SETTINGS_TILE` 等权限与服务 |
| `kotlin/.../HoshinaVpnService.kt` | 从内嵌核心 `GET /api/platform/android/config` 读取分应用代理规则（`all`/`bypass`/`allow`）、排除自身包名防环路、API 33+ 绕过局域网私有网段、配置 MTU/DNS 并拉起常驻通知 |
| `kotlin/.../HoshinaTileService.kt` | 下拉控制中心快捷磁贴（Quick Settings Tile），支持一键启停 VPN |
| `kotlin/.../MainActivity.kt` | 处理 Android 13+ 通知权限与 `VpnService.prepare()` 系统授权弹窗，承载 NSH Android 视图 |

## 与 Rust 核心的桥接

`crates/hoshina-core/src/platform/android.rs` 提供了两个运行时接口：
- `AndroidVpnBridge::attach_tun_fd(fd)`：接收 `HoshinaVpnService` 通过 `VpnService.Builder.establish()` 创建的 TUN 文件描述符。
- `AndroidVpnBridge::register_protect_callback(cb)`：注册 Kotlin 侧 `VpnService.protect(socketFd)` 回调，避免 `meow-rs` 和 `easytier` 的出站 socket 再次回环进 TUN。

## 交叉编译校验

```bash
export ANDROID_NDK_HOME=/path/to/android-ndk
export CMAKE_TOOLCHAIN_FILE_aarch64_linux_android=$PWD/cmake/android-arm64.cmake
cargo check --target aarch64-linux-android -p hoshina-core
```
