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
  type VpnPreferences,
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
  pal,
  R,
  S,
  type AppearanceMode,
} from "../theme";

const REMOTE_URL_KEY = "hoshina.remote_api_url";

export function SettingsPage(props: {
  embeddedUrl: string;
  onOpenAdvanced?: (target: "publications" | "mcp") => void;
}) {
  const settings = signal<Settings | null>(null);
  const vpnPrefs = signal<VpnPreferences | null>(null);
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

  const isAndroid = platform.os === "android";
  const isMobile = isAndroid || platform.os === "ios";

  async function load() {
    try {
      const [s, vp, ps, pc, ac] = await Promise.all([
        api.getSettings(),
        api.vpnPreferences().catch(() => null),
        api.platformStatus().catch(() => null),
        api.platformConfig().catch(() => null),
        api.androidConfig().catch(() => null),
      ]);
      settings.set(s);
      if (vp) vpnPrefs.set(vp);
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

  async function saveStudioSettings() {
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
      const saved = await api.saveSettings({ ...cur, template: parsedTemplate });
      settings.set(saved);
      templateJson.set(JSON.stringify(saved.template, null, 2));
      notice.set({ text: "高级设置已保存", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function toggleTunnelSuite(enabled: boolean) {
    const cur = vpnPrefs();
    if (!cur) return;
    busy.set(true);
    try {
      const next = await api.saveVpnPreferences({
        ...cur,
        enable_tunnel_suite: enabled,
        enable_bridge: enabled,
      });
      vpnPrefs.set(next);
      notice.set({
        text: enabled
          ? "已开启 EasyTier P2P / NFrp 内网穿透套件（可在「代理」页查看）"
          : "已关闭内网穿透套件并停止相关通道",
        tone: "ok",
      });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "切换失败", tone: "err" });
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
      notice.set({ text: e?.message ?? "保存失败", tone: "err" });
    }
  }

  async function saveDesktopAdvanced() {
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
      notice.set({ text: "绕过列表与 TUN 偏好已保存", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存失败", tone: "err" });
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
        } catch {}
      }
      const res = await api.setAutoStart(enabled);
      platCfg.update((c) => (c ? { ...c, auto_launch: res.enabled } : c));
      platStatus.set(await api.platformStatus());
      notice.set({ text: res.enabled ? "已开启开机自启" : "已关闭开机自启", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "设置开机自启失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function saveAndroidPatch(patch: Partial<AndroidVpnConfig>, msg?: string) {
    const cur = androidCfg();
    if (!cur) return;
    const next: AndroidVpnConfig = {
      ...cur,
      ...patch,
      package_list:
        patch.package_list ??
        androidPkgsText()
          .split(/\r?\n/)
          .map((s) => s.trim())
          .filter(Boolean),
      dns_servers:
        patch.dns_servers ??
        androidDnsText()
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
      notice.set({ text: msg ?? "Android 分应用设置已保存", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function clearCache() {
    busy.set(true);
    try {
      await api.clearCache();
      notice.set({ text: "已清空全部订阅缓存", tone: "ok" });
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
      notice.set({ text: "已切回本机内嵌内核", tone: "ok" });
      await load();
      return;
    }
    const target = remoteUrlInput().trim().replace(/\/+$/, "");
    if (!target.startsWith("http://") && !target.startsWith("https://")) {
      notice.set({ text: "地址须以 http:// 或 https:// 开头", tone: "err" });
      return;
    }
    await Storage.setItem(REMOTE_URL_KEY, target);
    setApiBaseUrl(target);
    notice.set({ text: `已连接远端服务 (${target})`, tone: "ok" });
    await load();
  }

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 880 }}>
        <PageHeader
          title="设置"
          subtitle="日常偏好与系统适配"
          right={<Badge label={`v${CoreRuntime.version()}`} tone="muted" />}
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        {/* 1. Appearance (Always Clean & Simple) */}
        <GroupSection title="通用" padded={false}>
          <SettingRow
            label="外观"
            hint="跟随系统浅色 / 深色模式"
            control={
              <SegmentedControl<AppearanceMode>
                compact
                items={[
                  { id: "system", label: "自动" },
                  { id: "light", label: "浅色" },
                  { id: "dark", label: "深色" },
                ]}
                value={appearanceMode()}
                onChange={(m) => applyAppearance(m)}
              />
            }
          />
        </GroupSection>

        {/* 2A. Desktop Everyday Switches (ONLY shown on desktop) */}
        {!isMobile && platCfg() && platStatus() ? (
          <GroupSection title="系统集成" padded={false}>
            <SettingRow
              label="系统代理"
              hint="关闭代理或退出应用时自动关闭，不会残留失效代理"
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
              label="连接时自动开启系统代理"
              divider
              control={
                <NativeSwitch
                  label="连接时自动开启系统代理"
                  checked={platCfg()!.system_proxy_auto_enable}
                  onChange={(v) =>
                    persistPlatformPatch({ system_proxy_auto_enable: v }, "已更新自动系统代理设置")
                  }
                />
              }
            />
            <SettingRow
              label="登录时自动启动"
              divider
              control={
                <NativeSwitch
                  label="登录时自动启动"
                  checked={platStatus()!.auto_launch_enabled || platCfg()!.auto_launch}
                  disabled={busy()}
                  onChange={(v) => toggleAutoStart(v)}
                />
              }
            />
            <SettingRow
              label="关闭窗口最小化到托盘"
              control={
                <NativeSwitch
                  label="关闭窗口最小化到托盘"
                  checked={platCfg()!.close_to_tray}
                  onChange={(v) =>
                    persistPlatformPatch({ close_to_tray: v }, "已更新托盘常驻设置")
                  }
                />
              }
            />
          </GroupSection>
        ) : null}

        {/* 2B. Android Everyday Switches (ONLY shown directly on Android) */}
        {isAndroid && androidCfg() ? (
          <GroupSection title="Android 代理设置" padded={false}>
            <SettingRow
              label="分应用代理"
              hint="控制哪些 App 走代理通道"
              divider
              control={
                <SegmentedControl<"all" | "bypass" | "allow">
                  compact
                  items={[
                    { id: "all", label: "全部" },
                    { id: "bypass", label: "绕过列表" },
                    { id: "allow", label: "仅代理列表" },
                  ]}
                  value={(androidCfg()!.per_app_mode as "all" | "bypass" | "allow") || "bypass"}
                  onChange={(m) => saveAndroidPatch({ per_app_mode: m }, "分应用模式已更新")}
                />
              }
            />
            <SettingRow
              label="绕过局域网"
              hint="家庭内网设备（路由器、NAS）直连不走代理"
              divider
              control={
                <NativeSwitch
                  label="绕过局域网"
                  checked={androidCfg()!.bypass_lan}
                  onChange={(v) => saveAndroidPatch({ bypass_lan: v })}
                />
              }
            />
            <SettingRow
              label="下拉快捷磁贴"
              control={
                <NativeSwitch
                  label="下拉快捷磁贴"
                  checked={androidCfg()!.quick_tile_enabled}
                  onChange={(v) => saveAndroidPatch({ quick_tile_enabled: v })}
                />
              }
            />
          </GroupSection>
        ) : null}

        {/* 3. Progressive Disclosure: Geek / Advanced Tools (Collapsed by default!) */}
        <DisclosureSection
          title="高级功能与开发者工具"
          subtitle="内网穿透（EasyTier P2P / NFrp）、规则脚本工坊、AI MCP、远端服务端与 TUN 参数"
        >
          <View style={{ backgroundColor: pal().bgCanvas, borderRadius: R.md, overflow: "hidden" }}>
            {vpnPrefs() ? (
              <SettingRow
                label="开启 EasyTier P2P / NFrp 内网穿透套件"
                hint="默认关闭；开启后在「代理」页显示 P2P 直连与 NFrp 自动回退标签"
                divider
                control={
                  <NativeSwitch
                    label="开启 P2P / FRP 穿透套件"
                    checked={vpnPrefs()!.enable_tunnel_suite}
                    disabled={busy()}
                    onChange={(v) => toggleTunnelSuite(v)}
                  />
                }
              />
            ) : null}
            {props.onOpenAdvanced ? (
              <>
                <SettingRow
                  label="多配置与 JS 规则脚本工坊"
                  hint="管理多个对外订阅、历史版本与自定义 JavaScript 节点规则"
                  divider
                  control={
                    <ActionButton
                      label="打开工坊"
                      small
                      onPress={() => props.onOpenAdvanced?.("publications")}
                    />
                  }
                />
                <SettingRow
                  label="AI 助手 / MCP 接口"
                  hint="签发凭据给 Claude / Codex 等 AI 工具自动管理订阅"
                  control={
                    <ActionButton
                      label="打开 MCP"
                      small
                      onPress={() => props.onOpenAdvanced?.("mcp")}
                    />
                  }
                />
              </>
            ) : null}
          </View>

          {/* Android package list & MTU/DNS (tucked inside Advanced) */}
          {androidCfg() ? (
            <DisclosureSection title="Android 分应用包名与 TUN 参数">
              <CodeArea
                label="分应用包名列表（每行一个，已自动排除星奈小筑自身）"
                value={androidPkgsText()}
                height={88}
                onChange={(v) => androidPkgsText.set(v)}
              />
              <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
                <TextField
                  label="MTU"
                  value={String(androidCfg()!.mtu)}
                  onChange={(v) =>
                    androidCfg.update((c) => (c ? { ...c, mtu: Number(v) || 9000 } : c))
                  }
                />
                <TextField
                  label="DNS 服务器"
                  value={androidDnsText()}
                  onChange={(v) => androidDnsText.set(v)}
                />
              </View>
              <ActionButton
                label="保存 Android 高级参数"
                variant="primary"
                small
                disabled={busy()}
                onPress={() => saveAndroidPatch({})}
              />
            </DisclosureSection>
          ) : null}

          {/* Desktop Bypass & TUN scripts (only on desktop, tucked inside Advanced) */}
          {!isMobile && platCfg() && platStatus() ? (
            <DisclosureSection
              title="代理绕过列表、终端命令与 TUN 服务脚本"
              subtitle={platStatus()!.tun_privilege_hint}
            >
              <CodeArea
                label="系统代理绕过域名/网段（每行一条）"
                value={bypassText()}
                height={96}
                onChange={(v) => bypassText.set(v)}
              />
              <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                <ActionButton
                  label="保存绕过列表"
                  variant="primary"
                  small
                  disabled={busy()}
                  onPress={saveDesktopAdvanced}
                />
                <CopyButton label="复制终端代理命令" text={platStatus()!.shell_proxy_export} small />
                <CopyButton label="复制 TUN 提权脚本" text={platStatus()!.service_script} small />
              </View>
              <CodeArea
                label={platStatus()!.service_script_title}
                value={platStatus()!.service_script}
                height={110}
                readonly
              />
            </DisclosureSection>
          ) : null}

          {/* Remote daemon + Public Base URL + Global JSON Template */}
          <DisclosureSection
            title="远端服务端、公网订阅域名与底稿模板"
            subtitle={`当前内核：${apiBaseUrl()}`}
          >
            <View style={{ flexDirection: "row", gap: S.xs, alignItems: "flex-end", flexWrap: "wrap" }}>
              <TextField
                label="远端 hoshina-daemon 地址（留空使用本机内核）"
                value={remoteUrlInput()}
                placeholder="http://192.168.1.10:3001"
                onChange={(v) => remoteUrlInput.set(v)}
              />
              <ActionButton label="连接远端" small onPress={() => applyRemoteUrl(false)} />
              <ActionButton label="切回本机" variant="primary" small onPress={() => applyRemoteUrl(true)} />
            </View>

            {settings() ? (
              <>
                <TextField
                  label="公网对外订阅域名（用于生成其他设备可用的 /sub/default 链接）"
                  value={settings()!.base_url}
                  placeholder="https://sub.example.com"
                  onChange={(v) => settings.update((s) => (s ? { ...s, base_url: v } : s))}
                />
                <View style={{ backgroundColor: pal().bgCanvas, borderRadius: R.md, overflow: "hidden" }}>
                  <SettingRow
                    label="拉取订阅时走 HTTP 代理"
                    control={
                      <NativeSwitch
                        label="拉取订阅走代理"
                        checked={settings()!.subscription_proxy_enabled}
                        onChange={(v) =>
                          settings.update((s) =>
                            s
                              ? {
                                  ...s,
                                  subscription_proxy_enabled: v,
                                  subscription_http_proxy:
                                    v && !s.subscription_http_proxy
                                      ? "http://127.0.0.1:7890"
                                      : s.subscription_http_proxy,
                                }
                              : s,
                          )
                        }
                      />
                    }
                  />
                </View>
                {settings()!.subscription_proxy_enabled ? (
                  <TextField
                    label="拉取代理地址"
                    value={settings()!.subscription_http_proxy ?? ""}
                    placeholder="http://127.0.0.1:7890"
                    onChange={(v) =>
                      settings.update((s) =>
                        s ? { ...s, subscription_http_proxy: v.trim() || null } : s,
                      )
                    }
                  />
                ) : null}
                <CodeArea
                  label="全局基础模板 JSON"
                  value={templateJson()}
                  height={160}
                  onChange={(v) => templateJson.set(v)}
                />
                <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                  <ActionButton
                    label="保存高级设置"
                    variant="primary"
                    small
                    disabled={busy()}
                    onPress={saveStudioSettings}
                  />
                  <ActionButton
                    label="清空订阅缓存"
                    variant="danger"
                    small
                    disabled={busy()}
                    onPress={clearCache}
                  />
                </View>
              </>
            ) : null}
          </DisclosureSection>
        </DisclosureSection>
      </View>
    </Scroll>
  );
}
