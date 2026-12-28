import { effect, platform, Scroll, signal, Storage, Text, View } from "nsh";
import { Application } from "nsh/desktop";
import { CoreRuntime } from "hoshina-native";
import {
  api,
  apiBaseUrl,
  setApiBaseUrl,
  type AndroidVpnConfig,
  type DaemonConnectInfo,
  type PlatformConfig,
  type PlatformStatus,
  type Settings,
  type VpnPreferences,
} from "../api";
import {
  ActionButton,
  Badge,
  CopyButton,
  DisclosureSection,
  GroupSection,
  NativeSwitch,
  Notice,
  PageHeader,
  SegmentedControl,
  SettingRow,
  TextField,
  ToggleChip,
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

// Curated Android app groups so users never have to type raw package names!
const ANDROID_APP_PRESETS: { id: string; label: string; packages: string[] }[] = [
  {
    id: "social",
    label: "微信 / QQ",
    packages: ["com.tencent.mm", "com.tencent.mobileqq", "com.tencent.wework"],
  },
  {
    id: "finance",
    label: "支付宝 / 云闪付",
    packages: ["com.eg.android.AlipayGphone", "com.unionpay"],
  },
  {
    id: "travel",
    label: "高德 / 百度地图 / 滴滴",
    packages: ["com.autonavi.minimap", "com.baidu.BaiduMap", "com.sdu.didi.psnger"],
  },
  {
    id: "shop",
    label: "淘宝 / 京东 / 美团",
    packages: ["com.taobao.taobao", "com.jingdong.app.mall", "com.sankuai.meituan"],
  },
  {
    id: "media",
    label: "抖音 / B站 / 小红书",
    packages: ["com.ss.android.ugc.aweme", "tv.danmaku.bili", "com.xingin.xhs"],
  },
];

type AndroidDnsPreset = "balanced" | "cn_fast" | "overseas";

function detectDnsPreset(cfg: AndroidVpnConfig): AndroidDnsPreset {
  const joined = cfg.dns_servers.join(",");
  if (joined.includes("1.1.1.1") || joined.includes("8.8.8.8")) return "overseas";
  if (joined.includes("119.29.29.29")) return "cn_fast";
  return "balanced";
}

function dnsPresetPatch(preset: AndroidDnsPreset): Partial<AndroidVpnConfig> {
  if (preset === "cn_fast") {
    return { dns_servers: ["223.5.5.5", "119.29.29.29"], mtu: 9000 };
  }
  if (preset === "overseas") {
    return { dns_servers: ["1.1.1.1", "8.8.8.8"], mtu: 1500 };
  }
  return { dns_servers: ["172.19.0.2", "223.5.5.5"], mtu: 9000 };
}

// Curated Desktop bypass groups so users never have to hand-edit CIDR / wildcard lists!
const DESKTOP_BYPASS_PRESETS: { id: string; label: string; entries: string[] }[] = [
  {
    id: "lan",
    label: "本机与局域网",
    entries: ["localhost", "127.0.0.1", "::1", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"],
  },
  {
    id: "corp",
    label: "企业内网域名",
    entries: ["*.local", "*.lan", "*.internal", "*.corp"],
  },
  {
    id: "os_updates",
    label: "系统与应用更新直连",
    entries: ["*.apple.com", "*.icloud.com", "*.windowsupdate.com", "*.microsoft.com"],
  },
];

export function SettingsPage(props: {
  embeddedUrl: string;
  onOpenAdvanced?: (target: "publications" | "mcp") => void;
}) {
  const settings = signal<Settings | null>(null);
  const vpnPrefs = signal<VpnPreferences | null>(null);
  const platStatus = signal<PlatformStatus | null>(null);
  const platCfg = signal<PlatformConfig | null>(null);
  const androidCfg = signal<AndroidVpnConfig | null>(null);
  const daemonInfo = signal<DaemonConnectInfo | null>(null);

  const installedApps = signal<string[]>([]);
  const appSearch = signal("");
  const remoteUriInput = signal("");
  const tunFallbackCmd = signal<string | null>(null);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);
  const busy = signal(false);

  const isAndroid = platform.os === "android";
  const isMobile = isAndroid || platform.os === "ios";

  async function load() {
    try {
      const [s, vp, ps, pc, ac, di] = await Promise.all([
        api.getSettings(),
        api.vpnPreferences().catch(() => null),
        api.platformStatus().catch(() => null),
        api.platformConfig().catch(() => null),
        api.androidConfig().catch(() => null),
        api.daemonConnectUri().catch(() => null),
      ]);
      settings.set(s);
      if (vp) vpnPrefs.set(vp);
      if (ps) platStatus.set(ps);
      if (pc) platCfg.set(pc);
      if (ac) androidCfg.set(ac);
      if (di) daemonInfo.set(di);
      const savedRemote = (await Storage.getItem(REMOTE_URL_KEY)) ?? "";
      remoteUriInput.set(savedRemote);
      if (isAndroid) {
        try {
          const parsed = JSON.parse(CoreRuntime.installedApps());
          if (Array.isArray(parsed)) installedApps.set(parsed);
        } catch {}
      }
    } catch (e: any) {
      notice.set({ text: e?.message ?? "加载设置失败", tone: "err" });
    }
  }

  effect(() => {
    load();
  });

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
          ? "已开启「回家通道」（可在「代理」页一键生成或粘贴配对码）"
          : "已关闭回家通道并停止相关隧道",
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
      platStatus.set(await api.platformStatus());
      if (msg) notice.set({ text: msg, tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存失败", tone: "err" });
    }
  }

  async function toggleDesktopBypassPreset(entries: string[]) {
    const cur = platCfg();
    if (!cur) return;
    const allPresent = entries.every((e) => cur.system_proxy_bypass.includes(e));
    const nextList = allPresent
      ? cur.system_proxy_bypass.filter((x) => !entries.includes(x))
      : Array.from(new Set([...cur.system_proxy_bypass, ...entries]));
    await persistPlatformPatch({ system_proxy_bypass: nextList }, "绕过场景已更新");
  }

  async function toggleSysProxy(enabled: boolean) {
    busy.set(true);
    try {
      const res = await api.setSysProxy({
        enabled,
        bypass: platCfg()?.system_proxy_bypass,
      });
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

  async function handleAuthorizeTun() {
    busy.set(true);
    try {
      const res = await api.authorizeTun();
      tunFallbackCmd.set(res.fallback_script ?? null);
      platStatus.set(await api.platformStatus());
      notice.set({ text: res.message, tone: res.ok ? "ok" : "info" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "TUN 授权失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function saveAndroidPatch(patch: Partial<AndroidVpnConfig>, msg?: string) {
    const cur = androidCfg();
    if (!cur) return;
    const next: AndroidVpnConfig = { ...cur, ...patch };
    busy.set(true);
    try {
      const saved = await api.saveAndroidConfig(next);
      androidCfg.set(saved);
      notice.set({ text: msg ?? "Android 设置已保存", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function toggleAndroidPresetGroup(packages: string[]) {
    const cur = androidCfg();
    if (!cur) return;
    const allIn = packages.every((p) => cur.package_list.includes(p));
    const nextList = allIn
      ? cur.package_list.filter((p) => !packages.includes(p))
      : Array.from(new Set([...cur.package_list, ...packages]));
    await saveAndroidPatch({ package_list: nextList }, "分应用列表已更新");
  }

  async function toggleSingleAndroidPkg(pkg: string) {
    const cur = androidCfg();
    if (!cur) return;
    const nextList = cur.package_list.includes(pkg)
      ? cur.package_list.filter((p) => p !== pkg)
      : [...cur.package_list, pkg];
    await saveAndroidPatch({ package_list: nextList }, "分应用列表已更新");
  }

  async function savePortOrTemplatePatch(
    patch: { mixed_port?: number; ipv6?: boolean; subProxy?: boolean },
    msg: string,
  ) {
    const cur = settings();
    if (!cur) return;
    const nextTemplate: Record<string, unknown> = { ...(cur.template || {}) };
    if (patch.mixed_port !== undefined) nextTemplate["mixed-port"] = patch.mixed_port;
    if (patch.ipv6 !== undefined) nextTemplate["ipv6"] = patch.ipv6;
    const nextSettings: Settings = {
      ...cur,
      template: nextTemplate,
      subscription_proxy_enabled:
        patch.subProxy !== undefined ? patch.subProxy : cur.subscription_proxy_enabled,
      subscription_http_proxy:
        patch.subProxy === true && !cur.subscription_http_proxy
          ? `http://127.0.0.1:${(nextTemplate["mixed-port"] as number) || 7890}`
          : cur.subscription_http_proxy,
    };
    busy.set(true);
    try {
      const saved = await api.saveSettings(nextSettings);
      settings.set(saved);
      if (patch.mixed_port !== undefined && vpnPrefs()) {
        const vp = await api.saveVpnPreferences({
          ...vpnPrefs()!,
          mixed_port: patch.mixed_port,
        });
        vpnPrefs.set(vp);
      }
      notice.set({ text: msg, tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function applyRemoteConnectUri(useEmbedded: boolean) {
    if (useEmbedded) {
      await Storage.removeItem(REMOTE_URL_KEY);
      remoteUriInput.set("");
      setApiBaseUrl(props.embeddedUrl);
      notice.set({ text: "已切回本机内嵌内核", tone: "ok" });
      await load();
      return;
    }
    const raw = remoteUriInput().trim();
    const cleaned = raw
      .replace(/^hoshina-daemon:\/\//i, "")
      .replace(/\/+$/, "");
    if (!cleaned.startsWith("http://") && !cleaned.startsWith("https://")) {
      notice.set({ text: "请粘贴 hoshina-daemon:// 连接串或 http(s):// 地址", tone: "err" });
      return;
    }
    await Storage.setItem(REMOTE_URL_KEY, cleaned);
    setApiBaseUrl(cleaned);
    notice.set({ text: `已接入远端服务（${cleaned}）`, tone: "ok" });
    await load();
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

  const filteredInstalledApps = () => {
    const q = appSearch().trim().toLowerCase();
    const list = installedApps();
    if (!q) return list.slice(0, 24);
    return list.filter((p) => p.toLowerCase().includes(q)).slice(0, 24);
  };

  const currentPort = () =>
    String((settings()?.template?.["mixed-port"] as number) || vpnPrefs()?.mixed_port || 7890);

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 880 }}>
        <PageHeader
          title="设置"
          subtitle="日常偏好与系统适配 · 全可视化预设，无需手敲参数"
          right={<Badge label={`v${CoreRuntime.version()}`} tone="muted" />}
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        {/* 1. Appearance */}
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

        {/* 2A. Desktop Everyday Switches & One-Click TUN */}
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
              label="TUN 虚拟网卡模式"
              hint={
                platStatus()!.tun_privileged
                  ? "已授权，支持全局接管终端与游戏流量"
                  : "接管全部应用流量（点击右侧一键系统弹窗授权，无需手动敲脚本）"
              }
              divider
              control={
                platStatus()!.tun_privileged ? (
                  <NativeSwitch
                    label="TUN 模式"
                    checked={platCfg()!.tun_enabled}
                    onChange={(v) => persistPlatformPatch({ tun_enabled: v }, "TUN 偏好已更新")}
                  />
                ) : (
                  <ActionButton
                    label="一键授权 TUN"
                    variant="secondary"
                    small
                    disabled={busy()}
                    onPress={handleAuthorizeTun}
                  />
                )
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

        {tunFallbackCmd() ? (
          <GroupSection
            title="无图形提权窗口时的快捷授权"
            subtitle="复制并在本机终端运行一次即可完成 TUN 授权"
          >
            <CopyButton text={tunFallbackCmd()!} label="复制终端授权命令" small />
          </GroupSection>
        ) : null}

        {/* 2B. Android Everyday Visual Controls (NO raw package/MTU/DNS inputs!) */}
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
                    { id: "bypass", label: "绕过所选" },
                    { id: "allow", label: "仅代理所选" },
                  ]}
                  value={(androidCfg()!.per_app_mode as "all" | "bypass" | "allow") || "bypass"}
                  onChange={(m) => saveAndroidPatch({ per_app_mode: m }, "分应用模式已更新")}
                />
              }
            />
            {androidCfg()!.per_app_mode !== "all" ? (
              <View style={{ paddingHorizontal: S.md, paddingVertical: S.sm, gap: S.xs }}>
                <Text style={{ fontSize: 12, fontWeight: "600", color: pal().textSecondary }}>
                  常用国内应用一键勾选（已选 {androidCfg()!.package_list.length} 个）
                </Text>
                <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                  {ANDROID_APP_PRESETS.map((g) => (
                    <ToggleChip
                      label={g.label}
                      checked={g.packages.every((p) => androidCfg()!.package_list.includes(p))}
                      onToggle={() => toggleAndroidPresetGroup(g.packages)}
                    />
                  ))}
                </View>
                {installedApps().length > 0 ? (
                  <View style={{ gap: S.xs, paddingTop: 4 }}>
                    <TextField
                      label="搜索本机已安装应用"
                      value={appSearch()}
                      placeholder="输入关键词筛选（如 chrome / bilibili）"
                      onChange={(v) => appSearch.set(v)}
                    />
                    <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
                      {filteredInstalledApps().map((pkg) => (
                        <ToggleChip
                          label={pkg.split(".").slice(-1)[0] || pkg}
                          checked={androidCfg()!.package_list.includes(pkg)}
                          onToggle={() => toggleSingleAndroidPkg(pkg)}
                        />
                      ))}
                    </View>
                  </View>
                ) : null}
              </View>
            ) : null}
            <SettingRow
              label="DNS 解析策略"
              hint="自动匹配最优 MTU 与 DNS 服务器"
              divider
              control={
                <SegmentedControl<AndroidDnsPreset>
                  compact
                  items={[
                    { id: "balanced", label: "默认均衡" },
                    { id: "cn_fast", label: "国内极速" },
                    { id: "overseas", label: "海外隐私" },
                  ]}
                  value={detectDnsPreset(androidCfg()!)}
                  onChange={(p) => saveAndroidPatch(dnsPresetPatch(p), "DNS 与 MTU 预设已切换")}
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

        {/* 3. Progressive Disclosure: Advanced Capabilities (Still Visual & Zero-Form!) */}
        <DisclosureSection
          title="进阶功能与跨设备协作"
          subtitle="一键回家通道（P2P / NFrp）、多订阅工坊、AI 助手、绕过场景与远端连接串"
        >
          <View style={{ backgroundColor: pal().bgCanvas, borderRadius: R.md, overflow: "hidden" }}>
            {vpnPrefs() ? (
              <SettingRow
                label="开启「回家通道」（EasyTier P2P + NFrp 自动兜底）"
                hint="默认关闭；开启后在「代理」页一键生成或粘贴配对码直连内网"
                divider
                control={
                  <NativeSwitch
                    label="开启回家通道"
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
                  label="多对外订阅与历史版本"
                  hint="管理多套对外分发订阅链接或回滚历史版本"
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
                  label="AI 助手（MCP 一键接入）"
                  hint="一键复制给 Claude / Codex 自动排查网络或管理订阅"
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

          {/* Desktop Bypass Scenario Chips (NO raw CIDR textarea!) */}
          {!isMobile && platCfg() && platStatus() ? (
            <View style={{ gap: S.xs }}>
              <Text style={{ fontSize: 13, fontWeight: "600", color: pal().textPrimary }}>
                系统代理自动绕过场景
              </Text>
              <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "center" }}>
                {DESKTOP_BYPASS_PRESETS.map((preset) => (
                  <ToggleChip
                    label={preset.label}
                    checked={preset.entries.every((e) => platCfg()!.system_proxy_bypass.includes(e))}
                    onToggle={() => toggleDesktopBypassPreset(preset.entries)}
                  />
                ))}
                <CopyButton label="复制终端代理命令" text={platStatus()!.shell_proxy_export} small />
              </View>
            </View>
          ) : null}

          {/* Clean Port & Network Preferences (NO raw JSON template textarea!) */}
          {settings() ? (
            <View style={{ backgroundColor: pal().bgCanvas, borderRadius: R.md, overflow: "hidden" }}>
              <SettingRow
                label="本地代理端口"
                hint="端口冲突时一键切换"
                divider
                control={
                  <SegmentedControl<"7890" | "7893" | "10808">
                    compact
                    items={[
                      { id: "7890", label: "7890" },
                      { id: "7893", label: "7893" },
                      { id: "10808", label: "10808" },
                    ]}
                    value={
                      (["7890", "7893", "10808"].includes(currentPort())
                        ? currentPort()
                        : "7890") as "7890" | "7893" | "10808"
                    }
                    onChange={(p) =>
                      savePortOrTemplatePatch({ mixed_port: Number(p) }, `本地代理端口已切换为 :${p}`)
                    }
                  />
                }
              />
              <SettingRow
                label="拉取订阅时走本机代理"
                hint="订阅链接直连被屏蔽时开启"
                divider
                control={
                  <NativeSwitch
                    label="拉取订阅走代理"
                    checked={settings()!.subscription_proxy_enabled}
                    onChange={(v) =>
                      savePortOrTemplatePatch(
                        { subProxy: v },
                        v ? "已开启通过本机代理拉取订阅" : "已切回直连拉取订阅",
                      )
                    }
                  />
                }
              />
              <SettingRow
                label="启用 IPv6 路由"
                divider
                control={
                  <NativeSwitch
                    label="启用 IPv6"
                    checked={Boolean(settings()!.template?.["ipv6"])}
                    onChange={(v) =>
                      savePortOrTemplatePatch({ ipv6: v }, v ? "已开启 IPv6" : "已关闭 IPv6")
                    }
                  />
                }
              />
              <SettingRow
                label="订阅缓存"
                hint="清理所有本地缓存并在下次刷新时重新拉取"
                control={
                  <ActionButton
                    label="清空缓存"
                    variant="danger"
                    small
                    disabled={busy()}
                    onPress={clearCache}
                  />
                }
              />
            </View>
          ) : null}

          {/* One-Line Remote Daemon Pairing (NAS / Docker / Headless Linux) */}
          <DisclosureSection
            title="连接远端服务端（Docker / NAS 无头模式）"
            subtitle={`当前内核：${apiBaseUrl()}`}
          >
            {daemonInfo() ? (
              <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "center" }}>
                <CopyButton
                  text={daemonInfo()!.connect_uri}
                  label="复制本机连接串"
                  small
                />
                <CopyButton
                  text={daemonInfo()!.default_sub_url}
                  label="复制局域网订阅地址"
                  small
                />
              </View>
            ) : null}
            <View style={{ flexDirection: "row", gap: S.xs, alignItems: "flex-end", flexWrap: "wrap" }}>
              <TextField
                label="粘贴远端连接串（支持 hoshina-daemon:// 或 http://）"
                value={remoteUriInput()}
                placeholder="hoshina-daemon://http://192.168.1.10:3001"
                onChange={(v) => remoteUriInput.set(v)}
              />
              <ActionButton label="一键接入" small onPress={() => applyRemoteConnectUri(false)} />
              <ActionButton
                label="切回本机"
                variant="primary"
                small
                onPress={() => applyRemoteConnectUri(true)}
              />
            </View>
          </DisclosureSection>
        </DisclosureSection>
      </View>
    </Scroll>
  );
}
