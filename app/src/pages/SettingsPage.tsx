import { effect, platform, Scroll, signal, Storage, Text, View } from "nsh";
import { Application } from "nsh/desktop";
import { CoreRuntime } from "hoshina-native";
import {
  api,
  apiBaseUrl,
  setApiBaseUrl,
  type AndroidVpnConfig,
  type PlatformConfig,
  type PlatformStatus,
  type Settings,
} from "../api";
import {
  ActionButton,
  Badge,
  CodeArea,
  CopyButton,
  DisclosureSection,
  GroupSection,
  NativeSwitch,
  Notice,
  PageHeader,
  SegmentedControl,
  SettingRow,
  TextField,
} from "../components/Ui";
import {
  appearanceMode,
  applyAppearance,
  R,
  S,
  pal,
  type AppearanceMode,
} from "../theme";

const REMOTE_URL_KEY = "hoshina.remote_api_url";

export function SettingsPage(props: { embeddedUrl: string }) {
  const settings = signal<Settings | null>(null);
  const templateJson = signal("");
  const remoteUrlInput = signal("");
  const platStatus = signal<PlatformStatus | null>(null);
  const platCfg = signal<PlatformConfig | null>(null);
  const bypassText = signal("");
  const androidCfg = signal<AndroidVpnConfig | null>(null);
  const androidPkgsText = signal("");
  const androidDnsText = signal("");
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);
  const busy = signal(false);

  const isMobile = platform.os === "android" || platform.os === "ios";

  async function load() {
    try {
      const [s, ps, pc, ac] = await Promise.all([
        api.getSettings(),
        api.platformStatus().catch(() => null),
        api.platformConfig().catch(() => null),
        api.androidConfig().catch(() => null),
      ]);
      settings.set(s);
      templateJson.set(JSON.stringify(s.template, null, 2));
      if (ps) platStatus.set(ps);
      if (pc) {
        platCfg.set(pc);
        bypassText.set(pc.system_proxy_bypass.join("\n"));
      }
      if (ac) {
        androidCfg.set(ac);
        androidPkgsText.set(ac.package_list.join("\n"));
        androidDnsText.set(ac.dns_servers.join(", "));
      }
      const savedRemote = (await Storage.getItem(REMOTE_URL_KEY)) ?? "";
      remoteUrlInput.set(savedRemote);
    } catch (e: any) {
      notice.set({ text: e?.message ?? "加载设置失败", tone: "err" });
    }
  }

  effect(() => {
    load();
  });

  async function save() {
    const cur = settings();
    if (!cur) return;
    let parsedTemplate: Record<string, unknown>;
    try {
      parsedTemplate = JSON.parse(templateJson());
      if (!parsedTemplate || typeof parsedTemplate !== "object" || Array.isArray(parsedTemplate)) {
        throw new Error("基础模板必须是 JSON 对象");
      }
    } catch (e: any) {
      notice.set({ text: `模板格式错误：${e?.message ?? "无效 JSON"}`, tone: "err" });
      return;
    }
    busy.set(true);
    try {
      const saved = await api.saveSettings({
        ...cur,
        template: parsedTemplate,
      });
      settings.set(saved);
      templateJson.set(JSON.stringify(saved.template, null, 2));
      notice.set({ text: "订阅与模板设置已保存", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存设置失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function persistPlatformPatch(patch: Partial<PlatformConfig>, msg?: string) {
    const cur = platCfg();
    if (!cur) return;
    const next: PlatformConfig = { ...cur, ...patch };
    platCfg.set(next);
    try {
      const saved = await api.savePlatformConfig(next);
      platCfg.set(saved);
      if (msg) notice.set({ text: msg, tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存系统适配失败", tone: "err" });
    }
  }

  async function saveDesktopPlatform() {
    const cur = platCfg();
    if (!cur) return;
    const next: PlatformConfig = {
      ...cur,
      system_proxy_bypass: bypassText()
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean),
    };
    busy.set(true);
    try {
      const saved = await api.savePlatformConfig(next);
      platCfg.set(saved);
      platStatus.set(await api.platformStatus());
      notice.set({ text: "桌面端系统适配配置已保存", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存系统适配失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function toggleSysProxy(enabled: boolean) {
    busy.set(true);
    try {
      const bypass = bypassText()
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean);
      const res = await api.setSysProxy({ enabled, bypass });
      platStatus.set(await api.platformStatus());
      notice.set({ text: res.message, tone: res.supported ? "ok" : "info" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "切换系统代理失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function toggleAutoStart(enabled: boolean) {
    busy.set(true);
    try {
      if (!isMobile) {
        try {
          await Application.setLaunchAtLogin(enabled);
        } catch {
          // Fallback to pure-Rust LaunchAgents / HKCU Run / XDG autostart
        }
      }
      const res = await api.setAutoStart(enabled);
      platCfg.update((c) => (c ? { ...c, auto_launch: res.enabled } : c));
      platStatus.set(await api.platformStatus());
      notice.set({
        text: res.enabled ? "已开启登录自启动" : "已关闭登录自启动",
        tone: "ok",
      });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "设置登录自启失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function saveAndroidAdaptation() {
    const cur = androidCfg();
    if (!cur) return;
    const next: AndroidVpnConfig = {
      ...cur,
      package_list: androidPkgsText()
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean),
      dns_servers: androidDnsText()
        .split(/[,\n]+/)
        .map((s) => s.trim())
        .filter(Boolean),
    };
    busy.set(true);
    try {
      const saved = await api.saveAndroidConfig(next);
      androidCfg.set(saved);
      androidPkgsText.set(saved.package_list.join("\n"));
      androidDnsText.set(saved.dns_servers.join(", "));
      notice.set({ text: "Android VpnService 分应用与 TUN 配置已保存", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存 Android 配置失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function clearCache() {
    busy.set(true);
    try {
      await api.clearCache();
      notice.set({ text: "已清空全部订阅来源缓存", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "清空缓存失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function applyRemoteUrl(useEmbedded: boolean) {
    if (useEmbedded) {
      await Storage.removeItem(REMOTE_URL_KEY);
      remoteUrlInput.set("");
      setApiBaseUrl(props.embeddedUrl);
      notice.set({ text: `已切回本机内嵌内核 (${props.embeddedUrl})`, tone: "ok" });
      await load();
      return;
    }
    const target = remoteUrlInput().trim().replace(/\/+$/, "");
    if (!target.startsWith("http://") && !target.startsWith("https://")) {
      notice.set({ text: "远端地址必须以 http:// 或 https:// 开头", tone: "err" });
      return;
    }
    await Storage.setItem(REMOTE_URL_KEY, target);
    setApiBaseUrl(target);
    notice.set({ text: `已切换到远端 hoshina-daemon (${target})`, tone: "ok" });
    await load();
  }

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 960 }}>
        <PageHeader
          title="系统设置"
          subtitle="外观主题、桌面/Android 系统级适配与远端无头内核连接"
          right={
            <Badge
              label={`${CoreRuntime.targetOs()} / ${CoreRuntime.targetArch()} · v${CoreRuntime.version()}`}
              tone="info"
            />
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        {/* 1. Appearance & Runtime */}
        <GroupSection title="外观与内核连接" padded={false}>
          <SettingRow
            label="界面外观"
            hint="自动跟随系统浅色/深色主题，或手动固定外观"
            divider
            control={
              <SegmentedControl<AppearanceMode>
                compact
                items={[
                  { id: "system", label: "跟随系统" },
                  { id: "light", label: "浅色" },
                  { id: "dark", label: "深色" },
                ]}
                value={appearanceMode()}
                onChange={(m) => applyAppearance(m)}
              />
            }
          />
          <SettingRow
            label="当前连接核心"
            hint={`${apiBaseUrl()} · 数据目录：${CoreRuntime.dataDir() || "默认"}`}
            control={<Badge dot label="内嵌纯 Rust" tone="ok" />}
          />
        </GroupSection>

        <DisclosureSection
          title="远端 hoshina-daemon 连接"
          subtitle="连接家中服务器 / NAS / Docker 上部署的无头 Hoshina Daemon"
        >
          <View style={{ flexDirection: "row", gap: S.sm, alignItems: "flex-end", flexWrap: "wrap" }}>
            <TextField
              label="远端 Daemon 地址（留空使用本机内嵌内核）"
              value={remoteUrlInput()}
              placeholder="http://192.168.1.10:3001"
              onChange={(v) => remoteUrlInput.set(v)}
            />
            <ActionButton
              label="连接远端"
              variant="secondary"
              onPress={() => applyRemoteUrl(false)}
            />
            <ActionButton
              label="切回本机内嵌"
              variant="primary"
              onPress={() => applyRemoteUrl(true)}
            />
          </View>
        </DisclosureSection>

        {/* 2. Desktop OS Adaptation (Clash Verge Rev style) */}
        {platCfg() && platStatus() ? (
          <View style={{ gap: S.sm }}>
            <GroupSection
              title="桌面端系统适配（macOS / Windows / Linux）"
              subtitle={`检测环境：${platStatus()!.desktop_env} · 代理后端：${platStatus()!.system_proxy_backend}`}
              padded={false}
              right={
                <Badge
                  dot
                  label={platStatus()!.tun_privileged ? "TUN 权限就绪" : "TUN 需提权/服务模式"}
                  tone={platStatus()!.tun_privileged ? "ok" : "warn"}
                />
              }
            >
              <SettingRow
                label="系统代理"
                hint={
                  platStatus()!.system_proxy_active
                    ? `已接管系统代理（${platStatus()!.system_proxy_endpoint ?? "127.0.0.1:7890"}）`
                    : "关闭内核或退出应用时自动还原，不留死代理"
                }
                divider
                control={
                  <NativeSwitch
                    label="系统代理"
                    checked={platStatus()!.system_proxy_active}
                    disabled={busy()}
                    onChange={(v) => toggleSysProxy(v)}
                  />
                }
              />
              <SettingRow
                label="启动内核时自动开启系统代理"
                hint="代理内核启动完成后自动接管桌面系统代理"
                divider
                control={
                  <NativeSwitch
                    label="启动内核自动开启系统代理"
                    checked={platCfg()!.system_proxy_auto_enable}
                    onChange={(v) =>
                      persistPlatformPatch({ system_proxy_auto_enable: v }, "已更新自动系统代理偏好")
                    }
                  />
                }
              />
              <SettingRow
                label="登录时自动启动"
                hint="macOS LaunchAgents / Windows HKCU Run / Linux XDG Autostart"
                divider
                control={
                  <NativeSwitch
                    label="登录自启动"
                    checked={platStatus()!.auto_launch_enabled || platCfg()!.auto_launch}
                    disabled={busy()}
                    onChange={(v) => toggleAutoStart(v)}
                  />
                }
              />
              <SettingRow
                label="关闭窗口最小化到系统托盘"
                hint="关闭主窗口后保持内核在菜单栏 / 托盘后台运行"
                control={
                  <NativeSwitch
                    label="关闭窗口最小化到托盘"
                    checked={platCfg()!.close_to_tray}
                    onChange={(v) =>
                      persistPlatformPatch({ close_to_tray: v }, "已更新托盘常驻行为")
                    }
                  />
                }
              />
            </GroupSection>

            <DisclosureSection
              title="高级：系统代理绕过列表、TUN 与服务模式脚本"
              subtitle={platStatus()!.tun_privilege_hint}
              badge={<Badge label={`Stack: ${platCfg()!.tun_stack}`} tone="muted" />}
            >
              <CodeArea
                label="系统代理绕过域名与网段（每行一条）"
                value={bypassText()}
                height={104}
                onChange={(v) => bypassText.set(v)}
              />

              <View
                style={{
                  backgroundColor: pal().bgCanvas,
                  borderRadius: R.md,
                  overflow: "hidden",
                }}
              >
                <SettingRow
                  label="TUN 协议栈"
                  hint="桌面端提权或无头 Linux 服务模式下生效"
                  divider
                  control={
                    <SegmentedControl<"mixed" | "system" | "gvisor">
                      compact
                      items={[
                        { id: "mixed", label: "mixed" },
                        { id: "system", label: "system" },
                        { id: "gvisor", label: "gvisor" },
                      ]}
                      value={(platCfg()!.tun_stack as "mixed" | "system" | "gvisor") || "mixed"}
                      onChange={(s) => platCfg.update((c) => (c ? { ...c, tun_stack: s } : c))}
                    />
                  }
                />
                <SettingRow
                  label="TUN DNS 劫持"
                  divider
                  control={
                    <NativeSwitch
                      label="TUN DNS 劫持"
                      checked={platCfg()!.tun_dns_hijack}
                      onChange={(v) => platCfg.update((c) => (c ? { ...c, tun_dns_hijack: v } : c))}
                    />
                  }
                />
                <SettingRow
                  label="严格路由 (Strict Route)"
                  control={
                    <NativeSwitch
                      label="严格路由"
                      checked={platCfg()!.tun_strict_route}
                      onChange={(v) => platCfg.update((c) => (c ? { ...c, tun_strict_route: v } : c))}
                    />
                  }
                />
              </View>

              <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                <ActionButton
                  label="保存桌面适配配置"
                  variant="primary"
                  disabled={busy()}
                  onPress={saveDesktopPlatform}
                />
                <CopyButton
                  label="复制终端代理环境变量"
                  text={platStatus()!.shell_proxy_export}
                />
                <CopyButton
                  label="复制提权/服务脚本"
                  text={platStatus()!.service_script}
                />
              </View>

              <CodeArea
                label={platStatus()!.service_script_title}
                value={platStatus()!.service_script}
                height={128}
                readonly
              />
            </DisclosureSection>
          </View>
        ) : null}

        {/* 3. Android Adaptation (FlClash style) — expanded by default on Android, collapsed on desktop */}
        {androidCfg() ? (
          <DisclosureSection
            title="Android 系统适配（VpnService / 分应用代理 / 快捷磁贴）"
            subtitle="无 Root 拉起系统 VpnService、排除自身防环路、分应用白名单/黑名单与下拉控制中心磁贴"
            defaultOpen={platform.os === "android"}
            badge={
              <Badge
                dot
                label={
                  platStatus()?.android_bridge.tun_fd_attached
                    ? "TUN fd 已挂载"
                    : "配置已同步至宿主"
                }
                tone={platStatus()?.android_bridge.tun_fd_attached ? "ok" : "info"}
              />
            }
          >
            <View
              style={{
                backgroundColor: pal().bgCanvas,
                borderRadius: R.md,
                overflow: "hidden",
              }}
            >
              <SettingRow
                label="分应用代理模式"
                hint="决定哪些 Android 应用流量进入 HoshinaVpnService"
                divider
                control={
                  <SegmentedControl<"all" | "bypass" | "allow">
                    compact
                    items={[
                      { id: "all", label: "全部代理 (all)" },
                      { id: "bypass", label: "绕过列表 (bypass)" },
                      { id: "allow", label: "仅代理列表 (allow)" },
                    ]}
                    value={(androidCfg()!.per_app_mode as "all" | "bypass" | "allow") || "bypass"}
                    onChange={(m) => androidCfg.update((c) => (c ? { ...c, per_app_mode: m } : c))}
                  />
                }
              />
              <SettingRow
                label="绕过局域网私有网段"
                hint="Android 13+ 自动 excludeRoute 10/8、172.16/12、192.168/16"
                divider
                control={
                  <NativeSwitch
                    label="绕过局域网"
                    checked={androidCfg()!.bypass_lan}
                    onChange={(v) => androidCfg.update((c) => (c ? { ...c, bypass_lan: v } : c))}
                  />
                }
              />
              <SettingRow
                label="允许应用绕过 (allowBypass)"
                divider
                control={
                  <NativeSwitch
                    label="允许应用绕过"
                    checked={androidCfg()!.allow_bypass}
                    onChange={(v) => androidCfg.update((c) => (c ? { ...c, allow_bypass: v } : c))}
                  />
                }
              />
              <SettingRow
                label="启用 IPv6 路由"
                divider
                control={
                  <NativeSwitch
                    label="启用 IPv6"
                    checked={androidCfg()!.enable_ipv6}
                    onChange={(v) => androidCfg.update((c) => (c ? { ...c, enable_ipv6: v } : c))}
                  />
                }
              />
              <SettingRow
                label="下拉快捷磁贴 (TileService)"
                divider
                control={
                  <NativeSwitch
                    label="快捷磁贴"
                    checked={androidCfg()!.quick_tile_enabled}
                    onChange={(v) => androidCfg.update((c) => (c ? { ...c, quick_tile_enabled: v } : c))}
                  />
                }
              />
              <SettingRow
                label="开机自动重连 VPN"
                control={
                  <NativeSwitch
                    label="开机自动重连"
                    checked={androidCfg()!.auto_connect_on_boot}
                    onChange={(v) => androidCfg.update((c) => (c ? { ...c, auto_connect_on_boot: v } : c))}
                  />
                }
              />
            </View>

            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="TUN MTU（FlClash 默认 9000）"
                value={String(androidCfg()!.mtu)}
                placeholder="9000"
                onChange={(v) =>
                  androidCfg.update((c) => (c ? { ...c, mtu: Number(v) || 9000 } : c))
                }
              />
              <TextField
                label="虚拟网卡 IPv4 CIDR"
                value={androidCfg()!.ipv4_address}
                placeholder="172.19.0.1/30"
                onChange={(v) => androidCfg.update((c) => (c ? { ...c, ipv4_address: v } : c))}
              />
              <TextField
                label="VPN DNS 服务器（逗号分隔）"
                value={androidDnsText()}
                placeholder="172.19.0.2, 223.5.5.5"
                onChange={(v) => androidDnsText.set(v)}
              />
              <TextField
                label="常驻通知标题"
                value={androidCfg()!.notification_title}
                placeholder="星奈小筑 VPN 运行中"
                onChange={(v) =>
                  androidCfg.update((c) => (c ? { ...c, notification_title: v } : c))
                }
              />
            </View>

            <CodeArea
              label="分应用包名列表（每行一个 Package Name，已自动排除星奈小筑自身）"
              value={androidPkgsText()}
              height={96}
              onChange={(v) => androidPkgsText.set(v)}
            />

            <View style={{ flexDirection: "row", gap: S.xs }}>
              <ActionButton
                label="保存 Android 适配配置"
                variant="primary"
                disabled={busy()}
                onPress={saveAndroidAdaptation}
              />
            </View>
          </DisclosureSection>
        ) : null}

        {/* 4. Studio Publication & Base Template Settings */}
        {settings() ? (
          <DisclosureSection
            title="订阅发布、拉取代理与共享底稿模板"
            subtitle="配置公网订阅 Base URL、拉取上游订阅的 HTTP 代理以及全局共享模板 JSON"
          >
            <TextField
              label="公网订阅 Base URL（用于生成 /sub/{id} 链接）"
              value={settings()!.base_url}
              placeholder="https://sub.example.com"
              onChange={(v) => settings.update((s) => (s ? { ...s, base_url: v } : s))}
            />

            <View
              style={{
                backgroundColor: pal().bgCanvas,
                borderRadius: R.md,
                overflow: "hidden",
              }}
            >
              <SettingRow
                label="拉取外部订阅时使用 HTTP 代理"
                hint="解决部分机场订阅在国内直连无法拉取的问题"
                control={
                  <NativeSwitch
                    label="拉取订阅使用代理"
                    checked={settings()!.subscription_proxy_enabled}
                    onChange={(v) =>
                      settings.update((s) => (s ? { ...s, subscription_proxy_enabled: v } : s))
                    }
                  />
                }
              />
            </View>

            <View style={{ flexDirection: "row", gap: S.sm, alignItems: "flex-end", flexWrap: "wrap" }}>
              <TextField
                label="订阅 HTTP 代理地址"
                value={settings()!.subscription_http_proxy ?? ""}
                placeholder="http://127.0.0.1:7890"
                onChange={(v) =>
                  settings.update((s) =>
                    s ? { ...s, subscription_http_proxy: v.trim() || null } : s,
                  )
                }
              />
              <ActionButton
                label="填入本机 7890"
                variant="ghost"
                onPress={() =>
                  settings.update((s) =>
                    s
                      ? {
                          ...s,
                          subscription_proxy_enabled: true,
                          subscription_http_proxy: "http://127.0.0.1:7890",
                        }
                      : s,
                  )
                }
              />
            </View>

            <CodeArea
              label="全局共享基础模板 JSON（保存时自动清理 proxies / proxy-groups）"
              value={templateJson()}
              height={200}
              onChange={(v) => templateJson.set(v)}
            />

            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton
                label="保存订阅设置"
                variant="primary"
                disabled={busy()}
                onPress={save}
              />
              <ActionButton
                label="清空外部来源缓存"
                variant="danger"
                disabled={busy()}
                onPress={clearCache}
              />
            </View>
          </DisclosureSection>
        ) : null}
      </View>
    </Scroll>
  );
}
