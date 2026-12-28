import { effect, platform, Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import {
  api,
  type FailoverConfig,
  type FailoverStatus,
  type NfrpConfig,
  type NfrpStatus,
  type P2pClientConfig,
  type P2pConfig,
  type P2pStatus,
  type PlatformStatus,
  type Profile,
  type Subscription,
  type VpnGroup,
  type VpnLog,
  type VpnPreferences,
  type VpnSnapshot,
} from "../api";
import {
  ActionButton,
  Badge,
  CodeArea,
  CopyButton,
  DisclosureSection,
  GroupSection,
  Hairline,
  MetricTile,
  NativeSwitch,
  Notice,
  PageHeader,
  SectionTitle,
  SegmentedControl,
  SettingRow,
  SubTabs,
  TextField,
  ToggleChip,
} from "../components/Ui";
import { formatBytes, formatRate, R, S, pal } from "../theme";

type VpnTab = "nodes" | "p2p" | "nfrp" | "failover" | "check" | "connections" | "logs";

export function VpnPage() {
  const tab = signal<VpnTab>("nodes");
  const snap = signal<VpnSnapshot | null>(null);
  const prefs = signal<VpnPreferences | null>(null);
  const platStatus = signal<PlatformStatus | null>(null);
  const groups = signal<VpnGroup[]>([]);
  const logs = signal<VpnLog[]>([]);
  const conns = signal<any[]>([]);
  const profiles = signal<Profile[]>([]);
  const sources = signal<Subscription[]>([]);

  const selectedKind = signal<string>("direct");
  const selectedId = signal<string>("direct");
  const optionsOpen = signal<boolean>(false);

  const p2pCfg = signal<P2pConfig | null>(null);
  const p2pStatus = signal<P2pStatus | null>(null);
  const p2pClient = signal<P2pClientConfig | null>(null);
  const p2pPeersText = signal("");

  const nfrpCfg = signal<NfrpConfig | null>(null);
  const nfrpStatus = signal<NfrpStatus | null>(null);

  const foCfg = signal<FailoverConfig | null>(null);
  const foStatus = signal<FailoverStatus | null>(null);

  const checkUrl = signal("https://www.gstatic.com/generate_204");
  const checkResult = signal<string>("");
  const delayMap = signal<Record<string, { text: string; ms?: number }>>({});

  const busy = signal(false);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);

  function showNotice(text: string, tone: "ok" | "err" | "info" = "info") {
    notice.set({ text, tone });
  }

  async function refreshAll() {
    try {
      const [s, pr, ps, profs, srcs, p2pS, nfrpS, foS] = await Promise.all([
        api.vpnStatus(),
        api.vpnPreferences(),
        api.platformStatus().catch(() => null),
        api.listProfiles().catch(() => [] as Profile[]),
        api.listSources().catch(() => [] as Subscription[]),
        api.p2pStatus().catch(() => null),
        api.nfrpStatus().catch(() => null),
        api.failoverStatus().catch(() => null),
      ]);
      snap.set(s);
      prefs.set(pr);
      if (ps) platStatus.set(ps);
      profiles.set(profs);
      sources.set(srcs);
      if (p2pS) p2pStatus.set(p2pS);
      if (nfrpS) nfrpStatus.set(nfrpS);
      if (foS) foStatus.set(foS);

      if (s.state === "running") {
        const [n, c, l] = await Promise.all([
          api.vpnNodes().catch(() => ({ groups: [], proxies: [] })),
          api.vpnConnections().catch(() => ({ uploadTotal: 0, downloadTotal: 0, connections: [] })),
          api.vpnLogs().catch(() => [] as VpnLog[]),
        ]);
        groups.set(n.groups);
        conns.set(c.connections ?? []);
        logs.set(l);
      } else {
        groups.set([]);
        conns.set([]);
        logs.set(await api.vpnLogs().catch(() => [] as VpnLog[]));
      }
    } catch (e: any) {
      showNotice(e?.message ?? "刷新状态失败", "err");
    }
  }

  async function loadConfigs() {
    try {
      const [pc, nc, fc] = await Promise.all([
        api.p2pGetConfig(),
        api.nfrpGetConfig(),
        api.failoverGetConfig(),
      ]);
      p2pCfg.set(pc);
      p2pPeersText.set(pc.public_peers.join("\n"));
      nfrpCfg.set(nc);
      foCfg.set(fc);
    } catch {
      // ignore initial load race
    }
  }

  effect(() => {
    refreshAll();
    loadConfigs();
    const timer = setInterval(refreshAll, 3500);
    return () => clearInterval(timer);
  });

  async function startVpn() {
    busy.set(true);
    try {
      const s = await api.vpnStart({
        kind: selectedKind(),
        id: selectedId(),
        tun: false,
      });
      snap.set(s);
      showNotice(`meow-rs 已启动（端口 ${s.mixed_port ?? 7890}）`, "ok");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "启动内核失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function stopVpn() {
    busy.set(true);
    try {
      const s = await api.vpnStop();
      snap.set(s);
      showNotice("meow-rs 内核已停止（如已开启系统代理将自动关闭）", "info");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "停止内核失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function switchProxyMode(mode: "rule" | "global" | "direct") {
    try {
      const s = await api.vpnSetMode(mode);
      snap.set(s);
      showNotice(`代理模式已切换为 ${mode.toUpperCase()}`, "ok");
    } catch (e: any) {
      showNotice(e?.message ?? "切换代理模式失败", "err");
    }
  }

  async function toggleSystemProxy(enabled: boolean) {
    try {
      const res = await api.setSysProxy({ enabled });
      showNotice(res.message, res.supported ? "ok" : "info");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "切换系统代理失败", "err");
    }
  }

  async function savePrefsPatch(patch: Partial<VpnPreferences>) {
    const cur = prefs();
    if (!cur) return;
    try {
      const next = await api.saveVpnPreferences({ ...cur, ...patch });
      prefs.set(next);
      if (!next.enable_tunnel_suite && (tab() === "p2p" || tab() === "nfrp" || tab() === "failover")) {
        tab.set("nodes");
      }
      showNotice(
        patch.enable_tunnel_suite === true
          ? "已开启 EasyTier P2P / NFrp 穿透套件"
          : patch.enable_tunnel_suite === false
            ? "已关闭 P2P / NFrp 穿透套件并停止相关通道"
            : "内核偏好已保存",
        "ok",
      );
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "保存失败", "err");
    }
  }

  async function selectNode(group: string, node: string) {
    try {
      await api.vpnChooseNode(group, node);
      showNotice(`策略组 ${group} 已切换至 ${node}`, "ok");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "切换节点失败", "err");
    }
  }

  async function testNodeDelay(name: string) {
    delayMap.update((m) => ({ ...m, [name]: { text: "测速中..." } }));
    try {
      const res = await api.vpnTestDelay(name);
      delayMap.update((m) => ({
        ...m,
        [name]:
          res.ok && res.delay != null
            ? { text: `${res.delay} ms`, ms: res.delay }
            : { text: res.error ?? "超时" },
      }));
    } catch (e: any) {
      delayMap.update((m) => ({ ...m, [name]: { text: e?.message ?? "失败" } }));
    }
  }

  async function runCheck() {
    checkResult.set("测试中...");
    try {
      const res = await api.vpnCheck(checkUrl());
      if (res.ok) {
        checkResult.set(`连通成功：HTTP ${res.status}（${res.latency_ms} ms）`);
      } else {
        checkResult.set(`连接失败：${res.error ?? "未知错误"}（${res.latency_ms} ms）`);
      }
    } catch (e: any) {
      checkResult.set(`测试失败：${e?.message ?? "未知错误"}`);
    }
  }

  async function saveP2p(andStart: boolean) {
    const cur = p2pCfg();
    if (!cur) return;
    const next: P2pConfig = {
      ...cur,
      public_peers: p2pPeersText()
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean),
    };
    busy.set(true);
    try {
      await api.p2pSaveConfig(next);
      p2pCfg.set(next);
      if (andStart) {
        const st = await api.p2pStart(next);
        p2pStatus.set(st);
        showNotice(`EasyTier P2P 已启动（${st.virtual_ip}）`, "ok");
      } else {
        showNotice("EasyTier P2P 配置已保存", "ok");
      }
      p2pClient.set(await api.p2pClientConfig());
    } catch (e: any) {
      showNotice(e?.message ?? "EasyTier 操作失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function stopP2p() {
    busy.set(true);
    try {
      p2pStatus.set(await api.p2pStop());
      showNotice("EasyTier P2P 已停止", "info");
    } catch (e: any) {
      showNotice(e?.message ?? "停止 P2P 失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function saveNfrp(andStart: boolean) {
    const cur = nfrpCfg();
    if (!cur) return;
    busy.set(true);
    try {
      await api.nfrpSaveConfig(cur);
      if (andStart) {
        nfrpStatus.set(await api.nfrpStart(cur));
        showNotice("NFrp 回退隧道已启动", "ok");
      } else {
        showNotice("NFrp 配置已保存", "ok");
      }
    } catch (e: any) {
      showNotice(e?.message ?? "NFrp 操作失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function stopNfrp() {
    busy.set(true);
    try {
      nfrpStatus.set(await api.nfrpStop());
      showNotice("NFrp 回退隧道已停止", "info");
    } catch (e: any) {
      showNotice(e?.message ?? "停止 NFrp 失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function saveFailover(andStart: boolean) {
    const cur = foCfg();
    if (!cur) return;
    busy.set(true);
    try {
      await api.failoverSaveConfig(cur);
      if (andStart) {
        foStatus.set(await api.failoverStart(cur));
        showNotice("智能双通道切换已启动（P2P 优先 → NFrp 回退）", "ok");
      } else {
        showNotice("智能切换配置已保存", "ok");
      }
    } catch (e: any) {
      showNotice(e?.message ?? "智能切换操作失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function switchFailoverMode(mode: "auto" | "p2p" | "nfrp") {
    try {
      const st = await api.failoverSwitch(mode);
      foStatus.set(st);
      foCfg.update((c) => (c ? { ...c, mode } : c));
      showNotice(`切换策略已改为 ${mode}`, "ok");
    } catch (e: any) {
      showNotice(e?.message ?? "切换失败", "err");
    }
  }

  const isRunning = () => snap()?.state === "running";
  const selectedLabel = () => {
    if (selectedKind() === "direct") return "内置直连模式";
    if (selectedKind() === "profile") {
      return profiles().find((x) => x.id === selectedId())?.name ?? selectedId();
    }
    return sources().find((x) => x.id === selectedId())?.name ?? selectedId();
  };

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 1080 }}>
        {/* Clean Apple HIG Page Header */}
        <PageHeader
          title="代理与网络"
          subtitle="纯 Rust 内嵌 meow-rs 内核 · 按需开启 EasyTier P2P 与 NFrp 回退"
          right={
            <View style={{ flexDirection: "row", gap: S.xs, alignItems: "center", flexWrap: "wrap" }}>
              <Badge
                dot
                label={isRunning() ? "meow-rs 运行中" : "meow-rs 已停止"}
                tone={isRunning() ? "ok" : "muted"}
              />
              {platform.os === "android" ? (
                <Badge
                  dot
                  label={
                    platStatus()?.android_bridge.tun_fd_attached
                      ? "Android TUN 已接管"
                      : "Android VpnService 待命"
                  }
                  tone={platStatus()?.android_bridge.tun_fd_attached ? "ok" : "info"}
                />
              ) : (
                <Badge
                  dot
                  label={
                    platStatus()?.system_proxy_active
                      ? `系统代理 ${platStatus()!.system_proxy_endpoint ?? "已开启"}`
                      : "系统代理关闭"
                  }
                  tone={platStatus()?.system_proxy_active ? "ok" : "muted"}
                />
              )}
              {prefs()?.enable_tunnel_suite ? (
                <Badge
                  dot
                  label={
                    foStatus()?.state === "running"
                      ? `主通道 ${foStatus()!.active_path.toUpperCase()}`
                      : p2pStatus()?.state === "running"
                        ? "P2P 在线"
                        : "P2P/FRP 已启用"
                  }
                  tone={
                    foStatus()?.active_path === "p2p" || p2pStatus()?.p2p_connected
                      ? "ok"
                      : foStatus()?.active_path === "nfrp"
                        ? "warn"
                        : "info"
                  }
                />
              ) : (
                <Badge label="P2P/FRP 已关闭" tone="muted" />
              )}
            </View>
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}
        {snap()?.error ? <Notice text={`错误：${snap()!.error}`} tone="err" /> : null}

        {/* Primary Control & Telemetry Card */}
        <GroupSection>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: S.sm,
              flexWrap: "wrap",
            }}
          >
            {/* Primary CTA + Secondary Action */}
            <View style={{ flexDirection: "row", gap: S.xs, alignItems: "center", flexWrap: "wrap" }}>
              <ActionButton
                label={isRunning() ? "应用并重启" : "启动代理"}
                variant="primary"
                disabled={busy()}
                onPress={startVpn}
              />
              {isRunning() ? (
                <ActionButton
                  label="停止代理"
                  variant="danger"
                  disabled={busy()}
                  onPress={stopVpn}
                />
              ) : null}
            </View>

            {/* Mode Segmented Control + Quick System Proxy Switch */}
            <View style={{ flexDirection: "row", gap: S.md, alignItems: "center", flexWrap: "wrap" }}>
              <SegmentedControl<"rule" | "global" | "direct">
                items={[
                  { id: "rule", label: "规则 Rule" },
                  { id: "global", label: "全局 Global" },
                  { id: "direct", label: "直连 Direct" },
                ]}
                value={(snap()?.mode as "rule" | "global" | "direct") || "rule"}
                onChange={(m) => switchProxyMode(m)}
              />
              {platform.os !== "android" ? (
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Text style={{ fontSize: 13, fontWeight: "500", color: pal().textSecondary }}>
                    系统代理
                  </Text>
                  <NativeSwitch
                    label="系统代理"
                    checked={platStatus()?.system_proxy_active ?? false}
                    onChange={(v) => toggleSystemProxy(v)}
                  />
                </View>
              ) : null}
            </View>
          </View>

          <Hairline />

          {/* Live Telemetry Row (tabular-nums) */}
          <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
            <MetricTile
              label="上传速率"
              value={isRunning() ? formatRate(snap()!.up_rate) : "—"}
              sub={isRunning() ? `累计 ${formatBytes(snap()!.up_total)}` : undefined}
            />
            <MetricTile
              label="下载速率"
              value={isRunning() ? formatRate(snap()!.down_rate) : "—"}
              sub={isRunning() ? `累计 ${formatBytes(snap()!.down_total)}` : undefined}
            />
            <MetricTile
              label="混合代理端口"
              value={snap()?.mixed_port ? `:${snap()!.mixed_port}` : "未监听"}
              accent={isRunning()}
              sub="HTTP + SOCKS5"
            />
            <MetricTile
              label="活动连接"
              value={String(snap()?.active_connections ?? 0)}
              sub={selectedLabel()}
            />
            {prefs()?.enable_tunnel_suite ? (
              <MetricTile
                label="内网桥接端口"
                value={snap()?.bridge_port ? `:${snap()!.bridge_port}` : "未开启"}
                sub="127.0.0.1"
              />
            ) : null}
          </View>
        </GroupSection>

        {/* Progressive Disclosure: Profile Selection & Kernel Preferences */}
        <DisclosureSection
          title="配置来源与内核选项"
          subtitle="切换运行配置、局域网共享及按需开启 EasyTier P2P / NFrp 穿透套件"
          badge={<Badge label={selectedLabel()} tone="info" />}
          open={optionsOpen()}
          onOpenChange={(v) => optionsOpen.set(v)}
        >
          <View style={{ gap: 6 }}>
            <Text style={{ fontSize: 12, fontWeight: "600", color: pal().textSecondary }}>
              运行配置来源
            </Text>
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ToggleChip
                label="内置直连模式"
                checked={selectedKind() === "direct"}
                onToggle={() => {
                  selectedKind.set("direct");
                  selectedId.set("direct");
                }}
              />
              {profiles().map((prof) => (
                <ToggleChip
                  label={`订阅: ${prof.name}`}
                  checked={selectedKind() === "profile" && selectedId() === prof.id}
                  onToggle={() => {
                    selectedKind.set("profile");
                    selectedId.set(prof.id);
                  }}
                />
              ))}
              {sources().map((s) => (
                <ToggleChip
                  label={`来源: ${s.name}`}
                  checked={selectedKind() === "subscription" && selectedId() === s.id}
                  onToggle={() => {
                    selectedKind.set("subscription");
                    selectedId.set(s.id);
                  }}
                />
              ))}
            </View>
          </View>

          {prefs() ? (
            <View
              style={{
                backgroundColor: pal().bgCanvas,
                borderRadius: R.md,
                overflow: "hidden",
              }}
            >
              <SettingRow
                label="局域网共享 (Allow LAN)"
                hint="允许局域网内其他设备连接本机混合代理端口"
                divider
                control={
                  <NativeSwitch
                    label="局域网共享"
                    checked={prefs()!.allow_lan}
                    onChange={(v) => savePrefsPatch({ allow_lan: v })}
                  />
                }
              />
              <SettingRow
                label="开启 EasyTier P2P / NFrp 穿透套件"
                hint="默认关闭；开启后将显示 P2P、NFrp 与智能双通道切换标签页"
                divider
                control={
                  <NativeSwitch
                    label="开启 P2P / FRP 穿透套件"
                    checked={prefs()!.enable_tunnel_suite}
                    onChange={(v) =>
                      savePrefsPatch({
                        enable_tunnel_suite: v,
                        enable_bridge: v,
                      })
                    }
                  />
                }
              />
              {prefs()!.enable_tunnel_suite ? (
                <SettingRow
                  label="P2P / FRP 内网桥接监听"
                  hint="仅在 127.0.0.1 开启 Shadowsocks 入站桥接供内网穿透转发"
                  divider
                  control={
                    <NativeSwitch
                      label="P2P / FRP 内网桥接"
                      checked={prefs()!.enable_bridge}
                      onChange={(v) => savePrefsPatch({ enable_bridge: v })}
                    />
                  }
                />
              ) : null}
              <SettingRow
                label="允许入站访问回环地址 (127.0.0.1)"
                hint="meow-rs 默认拦截回环目标，仅本机内网桥接场景需开启"
                control={
                  <NativeSwitch
                    label="允许入站访问回环"
                    checked={prefs()!.allow_inbound_loopback}
                    onChange={(v) => savePrefsPatch({ allow_inbound_loopback: v })}
                  />
                }
              />
            </View>
          ) : null}
        </DisclosureSection>

        {/* Sub-navigation Segmented Tabs */}
        <SubTabs<VpnTab>
          active={tab()}
          onSelect={(id) => tab.set(id)}
          items={
            prefs()?.enable_tunnel_suite
              ? [
                  { id: "nodes", label: "节点组" },
                  { id: "p2p", label: "EasyTier P2P" },
                  { id: "nfrp", label: "NFrp 回退" },
                  { id: "failover", label: "智能切换" },
                  { id: "check", label: "连接测试" },
                  { id: "connections", label: "活动连接" },
                  { id: "logs", label: "日志" },
                ]
              : [
                  { id: "nodes", label: "节点组" },
                  { id: "check", label: "连接测试" },
                  { id: "connections", label: "活动连接" },
                  { id: "logs", label: "日志" },
                ]
          }
        />

        {/* TAB 1: Nodes */}
        {tab() === "nodes" ? (
          <GroupSection
            title="策略组与节点"
            subtitle="点选节点即时切换并自动持久化，点击右侧图标单独测速"
          >
            {groups().length === 0 ? (
              <Text style={{ fontSize: 13, color: pal().textSecondary, paddingVertical: 6 }}>
                {isRunning()
                  ? "当前配置未定义可切换策略组（直连模式或无 proxy-groups）。"
                  : "点击上方「启动代理」后即可在此选择策略组节点并测速。"}
              </Text>
            ) : (
              <View style={{ gap: S.md }}>
                {groups().map((g) => (
                  <View
                    style={{
                      backgroundColor: pal().bgCanvas,
                      borderRadius: R.md,
                      padding: S.sm,
                      gap: S.xs,
                    }}
                  >
                    <View
                      style={{
                        flexDirection: "row",
                        justifyContent: "space-between",
                        alignItems: "center",
                        flexWrap: "wrap",
                        gap: 6,
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                        <Text style={{ fontSize: 14, fontWeight: "600", color: pal().textPrimary }}>
                          {g.name}
                        </Text>
                        <Badge label={g.type} tone="muted" />
                      </View>
                      <Badge dot label={g.now ?? "—"} tone="info" />
                    </View>
                    <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                      {g.all.map((member) => {
                        const active = g.now === member;
                        const d = delayMap()[member];
                        const delayTone =
                          d?.ms != null
                            ? d.ms < 150
                              ? pal().okFg
                              : d.ms < 400
                                ? pal().warnFg
                                : pal().errFg
                            : pal().textTertiary;
                        return (
                          <View
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              backgroundColor: active ? pal().accentSoft : pal().bgElevated,
                              borderWidth: 1,
                              borderColor: active ? pal().accent : pal().borderSubtle,
                              borderRadius: R.md,
                              overflow: "hidden",
                            }}
                          >
                            <Button
                              disabled={!g.selectable}
                              onPress={() => selectNode(g.name, member)}
                              style={{
                                paddingHorizontal: 11,
                                paddingVertical: 7,
                                minHeight: 34,
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 6,
                              }}
                            >
                              <Text
                                style={{
                                  fontSize: 13,
                                  fontWeight: active ? "600" : "500",
                                  color: active ? pal().accent : pal().textPrimary,
                                }}
                              >
                                {member}
                              </Text>
                              {d ? (
                                <Text
                                  style={{
                                    fontSize: 11,
                                    fontWeight: "600",
                                    color: delayTone,
                                    fontVariant: ["tabular-nums"],
                                  }}
                                >
                                  {d.text}
                                </Text>
                              ) : null}
                            </Button>
                            <Button
                              onPress={() => testNodeDelay(member)}
                              accessibilityLabel={`测试 ${member} 延迟`}
                              style={{
                                paddingHorizontal: 8,
                                paddingVertical: 7,
                                minHeight: 34,
                                borderLeftWidth: 1,
                                borderColor: pal().borderSubtle,
                                justifyContent: "center",
                              }}
                            >
                              <Text style={{ fontSize: 11, color: pal().textSecondary }}>测速</Text>
                            </Button>
                          </View>
                        );
                      })}
                    </View>
                  </View>
                ))}
              </View>
            )}
          </GroupSection>
        ) : null}

        {/* TAB 2: EasyTier P2P */}
        {tab() === "p2p" && p2pCfg() ? (
          <GroupSection
            title="EasyTier P2P 通道（内嵌 v2.7.2 · 无 TUN 纯用户态）"
            subtitle="通过公共 STUN / 中继建立加密 P2P 隧道，零 Root 权限，跨桌面与 Android"
            right={
              <Badge
                dot
                label={
                  p2pStatus()?.state === "running"
                    ? p2pStatus()!.p2p_connected
                      ? "已打通 P2P 直连"
                      : "运行中（等待对端）"
                    : "未启动"
                }
                tone={p2pStatus()?.p2p_connected ? "ok" : "muted"}
              />
            }
          >
            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap", alignItems: "center" }}>
              <SegmentedControl<"exit_node" | "client">
                items={[
                  { id: "exit_node", label: "内网出口端（家/公司）" },
                  { id: "client", label: "外部客户端（随身设备）" },
                ]}
                value={(p2pCfg()!.role as "exit_node" | "client") || "exit_node"}
                onChange={(r) => p2pCfg.update((c) => (c ? { ...c, role: r } : c))}
              />
              <ToggleChip
                label="无 TUN 用户态"
                checked={p2pCfg()!.no_tun}
                onToggle={(v) => p2pCfg.update((c) => (c ? { ...c, no_tun: v } : c))}
              />
              <ToggleChip
                label="开机自启 P2P"
                checked={p2pCfg()!.auto_start}
                onToggle={(v) => p2pCfg.update((c) => (c ? { ...c, auto_start: v, enabled: true } : c))}
              />
            </View>

            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="节点主机名"
                value={p2pCfg()!.hostname}
                onChange={(v) => p2pCfg.update((c) => (c ? { ...c, hostname: v } : c))}
              />
              <TextField
                label="网络名称（两端一致）"
                value={p2pCfg()!.network_name}
                onChange={(v) => p2pCfg.update((c) => (c ? { ...c, network_name: v } : c))}
              />
              <TextField
                label="网络密钥（两端一致）"
                value={p2pCfg()!.network_secret}
                masked
                onChange={(v) => p2pCfg.update((c) => (c ? { ...c, network_secret: v } : c))}
              />
            </View>

            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="本机虚拟 IP"
                value={p2pCfg()!.virtual_ip}
                placeholder="10.144.144.1"
                onChange={(v) => p2pCfg.update((c) => (c ? { ...c, virtual_ip: v } : c))}
              />
              <TextField
                label="内网出口目标虚拟 IP"
                value={p2pCfg()!.target_virtual_ip}
                placeholder="10.144.144.1"
                onChange={(v) => p2pCfg.update((c) => (c ? { ...c, target_virtual_ip: v } : c))}
              />
              <TextField
                label="桥接端口（SS 入站）"
                value={String(p2pCfg()!.bridge_port)}
                onChange={(v) =>
                  p2pCfg.update((c) => (c ? { ...c, bridge_port: Number(v) || 18388 } : c))
                }
              />
              <TextField
                label="客户端本地 SOCKS5 端口"
                value={String(p2pCfg()!.client_socks5_port)}
                onChange={(v) =>
                  p2pCfg.update((c) => (c ? { ...c, client_socks5_port: Number(v) || 10808 } : c))
                }
              />
            </View>

            <CodeArea
              label="公共 STUN / 中继节点（每行一条）"
              value={p2pPeersText()}
              height={84}
              onChange={(v) => p2pPeersText.set(v)}
            />

            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton
                label="保存并启动 P2P"
                variant="primary"
                disabled={busy()}
                onPress={() => saveP2p(true)}
              />
              <ActionButton
                label="仅保存配置"
                variant="secondary"
                disabled={busy()}
                onPress={() => saveP2p(false)}
              />
              <ActionButton
                label="停止 P2P"
                variant="danger"
                disabled={busy() || p2pStatus()?.state !== "running"}
                onPress={stopP2p}
              />
              <ActionButton
                label="生成 Clash 配置片段"
                variant="ghost"
                onPress={async () => {
                  try {
                    p2pClient.set(await api.p2pClientConfig());
                  } catch (e: any) {
                    showNotice(e?.message ?? "生成失败", "err");
                  }
                }}
              />
            </View>

            {(p2pStatus()?.peers.length ?? 0) > 0 ? (
              <View style={{ gap: S.xs }}>
                <Text style={{ fontSize: 13, fontWeight: "600", color: pal().textSecondary }}>
                  已发现对端节点（{p2pStatus()!.peers.length}）
                </Text>
                {p2pStatus()!.peers.map((peer) => (
                  <View
                    style={{
                      flexDirection: "row",
                      justifyContent: "space-between",
                      alignItems: "center",
                      padding: 10,
                      borderRadius: R.md,
                      backgroundColor: pal().bgCanvas,
                      flexWrap: "wrap",
                      gap: 8,
                    }}
                  >
                    <Text style={{ fontSize: 13, fontWeight: "600", color: pal().textPrimary }}>
                      {peer.hostname} ({peer.ipv4 || "无 IP"})
                    </Text>
                    <View style={{ flexDirection: "row", gap: 6 }}>
                      <Badge
                        dot
                        label={peer.is_p2p ? "P2P 直连" : `中继 cost=${peer.cost}`}
                        tone={peer.is_p2p ? "ok" : "warn"}
                      />
                      <Badge label={`${peer.latency_ms.toFixed(1)} ms`} tone="info" />
                      <Badge label={peer.tunnel_proto} tone="muted" />
                    </View>
                  </View>
                ))}
              </View>
            ) : null}

            {p2pClient() ? (
              <View style={{ gap: S.xs }}>
                <SectionTitle
                  title="外部客户端 Clash / EasyTier 配置片段"
                  subtitle={p2pClient()!.summary}
                  right={
                    <CopyButton
                      text={`${p2pClient()!.clash_proxy_yaml}\n${p2pClient()!.failover_group_yaml}`}
                      label="复制 Clash YAML"
                    />
                  }
                />
                <CodeArea
                  label="Clash Fallback 节点组片段"
                  value={`${p2pClient()!.clash_proxy_yaml}\n${p2pClient()!.failover_group_yaml}`}
                  readonly
                  height={168}
                />
              </View>
            ) : null}
          </GroupSection>
        ) : null}

        {/* TAB 3: NFrp Fallback */}
        {tab() === "nfrp" && nfrpCfg() ? (
          <GroupSection
            title="NFrp（Rust-Frp）回退隧道"
            subtitle="内嵌纯 Rust frp v1/v2 协议，兼容官方 Go frps 与 nfrp-server，P2P 不可用时兜底"
            right={
              <Badge
                dot
                label={nfrpStatus()?.state ?? "stopped"}
                tone={nfrpStatus()?.state === "connected" ? "ok" : nfrpStatus()?.error ? "err" : "muted"}
              />
            }
          >
            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="FRP 服务端地址（frps）"
                value={nfrpCfg()!.server_addr}
                placeholder="frp.example.com"
                onChange={(v) => nfrpCfg.update((c) => (c ? { ...c, server_addr: v } : c))}
              />
              <TextField
                label="控制端口"
                value={String(nfrpCfg()!.server_port)}
                onChange={(v) =>
                  nfrpCfg.update((c) => (c ? { ...c, server_port: Number(v) || 7000 } : c))
                }
              />
              <TextField
                label="认证 Token"
                value={nfrpCfg()!.token}
                masked
                onChange={(v) => nfrpCfg.update((c) => (c ? { ...c, token: v } : c))}
              />
            </View>

            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="代理名称"
                value={nfrpCfg()!.proxy_name}
                onChange={(v) => nfrpCfg.update((c) => (c ? { ...c, proxy_name: v } : c))}
              />
              <TextField
                label="公网暴露端口（remote_port）"
                value={String(nfrpCfg()!.remote_port)}
                onChange={(v) =>
                  nfrpCfg.update((c) => (c ? { ...c, remote_port: Number(v) || 18388 } : c))
                }
              />
              <TextField
                label="本地桥接端口（local_port）"
                value={String(nfrpCfg()!.local_port)}
                onChange={(v) =>
                  nfrpCfg.update((c) => (c ? { ...c, local_port: Number(v) || 18388 } : c))
                }
              />
            </View>

            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap", alignItems: "center" }}>
              <SegmentedControl<"v1" | "v2">
                items={[
                  { id: "v1", label: "协议 v1（官方默认）" },
                  { id: "v2", label: "协议 v2（AEAD）" },
                ]}
                value={(nfrpCfg()!.wire_version as "v1" | "v2") || "v1"}
                onChange={(w) => nfrpCfg.update((c) => (c ? { ...c, wire_version: w } : c))}
              />
              <ToggleChip
                label="开机自启 NFrp"
                checked={nfrpCfg()!.auto_start}
                onToggle={(v) => nfrpCfg.update((c) => (c ? { ...c, auto_start: v, enabled: true } : c))}
              />
            </View>

            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton
                label="保存并启动 NFrp"
                variant="primary"
                disabled={busy()}
                onPress={() => saveNfrp(true)}
              />
              <ActionButton
                label="仅保存配置"
                variant="secondary"
                disabled={busy()}
                onPress={() => saveNfrp(false)}
              />
              <ActionButton
                label="停止 NFrp"
                variant="danger"
                disabled={busy() || nfrpStatus()?.state === "stopped"}
                onPress={stopNfrp}
              />
            </View>

            {nfrpStatus()?.error ? <Notice text={`NFrp 状态：${nfrpStatus()!.error}`} tone="err" /> : null}
            {nfrpStatus()?.run_id ? (
              <Text style={{ fontSize: 12, color: pal().textSecondary }}>
                run_id: {nfrpStatus()!.run_id} · 已服务连接: {nfrpStatus()!.work_conns_served} · 重连: {nfrpStatus()!.reconnects}
              </Text>
            ) : null}
          </GroupSection>
        ) : null}

        {/* TAB 4: Failover Supervisor */}
        {tab() === "failover" && foCfg() ? (
          <GroupSection
            title="智能双通道切换（P2P 优先 → NFrp 自动回退）"
            subtitle="优先走 EasyTier P2P，失败自动无感切换慢速 NFrp，P2P 恢复自动切回"
            right={
              <Badge
                dot
                label={`当前通道: ${(foStatus()?.active_path ?? "stopped").toUpperCase()}`}
                tone={
                  foStatus()?.active_path === "p2p"
                    ? "ok"
                    : foStatus()?.active_path === "nfrp"
                      ? "warn"
                      : "muted"
                }
              />
            }
          >
            <SegmentedControl<"auto" | "p2p" | "nfrp">
              items={[
                { id: "auto", label: "自动（P2P 优先）" },
                { id: "p2p", label: "强制 P2P" },
                { id: "nfrp", label: "强制 NFrp" },
              ]}
              value={(foCfg()!.mode as "auto" | "p2p" | "nfrp") || "auto"}
              onChange={(m) => switchFailoverMode(m)}
            />

            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="本地统一入口端口"
                value={String(foCfg()!.listen_port)}
                onChange={(v) =>
                  foCfg.update((c) => (c ? { ...c, listen_port: Number(v) || 18390 } : c))
                }
              />
              <TextField
                label="EasyTier SOCKS5 端口（0=直拨）"
                value={String(foCfg()!.p2p_socks5_port)}
                onChange={(v) =>
                  foCfg.update((c) => (c ? { ...c, p2p_socks5_port: Number(v) || 0 } : c))
                }
              />
              <TextField
                label="P2P 目标（虚拟IP:端口）"
                value={foCfg()!.p2p_target}
                placeholder="10.144.144.1:18388"
                onChange={(v) => foCfg.update((c) => (c ? { ...c, p2p_target: v } : c))}
              />
              <TextField
                label="NFrp 回退目标（公网IP:端口）"
                value={foCfg()!.nfrp_target}
                placeholder="frp.example.com:18388"
                onChange={(v) => foCfg.update((c) => (c ? { ...c, nfrp_target: v } : c))}
              />
            </View>

            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton
                label="保存并启动智能切换"
                variant="primary"
                disabled={busy()}
                onPress={() => saveFailover(true)}
              />
              <ActionButton
                label="停止智能切换"
                variant="danger"
                disabled={busy() || foStatus()?.state !== "running"}
                onPress={async () => {
                  foStatus.set(await api.failoverStop());
                  showNotice("智能双通道切换已停止", "info");
                }}
              />
            </View>

            {foStatus() ? (
              <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                <Badge
                  dot
                  label={`P2P: ${foStatus()!.p2p_healthy ? `健康 (${foStatus()!.p2p_latency_ms ?? 0}ms)` : "不可达"}`}
                  tone={foStatus()!.p2p_healthy ? "ok" : "err"}
                />
                <Badge
                  dot
                  label={`NFrp: ${foStatus()!.nfrp_healthy ? `健康 (${foStatus()!.nfrp_latency_ms ?? 0}ms)` : "不可达"}`}
                  tone={foStatus()!.nfrp_healthy ? "ok" : "warn"}
                />
                <Badge label={`切换次数 ${foStatus()!.switches}`} tone="info" />
                <Badge label={`累计连接 ${foStatus()!.connections_total}`} tone="muted" />
              </View>
            ) : null}
          </GroupSection>
        ) : null}

        {/* TAB 5: Check Connection */}
        {tab() === "check" ? (
          <GroupSection
            title="代理连通性测试"
            subtitle="通过内嵌 meow-rs 混合代理发起 HTTP 探测"
          >
            <View style={{ flexDirection: "row", gap: S.sm, alignItems: "flex-end", flexWrap: "wrap" }}>
              <TextField
                label="测试 URL"
                value={checkUrl()}
                onChange={(v) => checkUrl.set(v)}
                placeholder="https://www.gstatic.com/generate_204"
              />
              <ActionButton label="开始测试" variant="primary" onPress={runCheck} />
            </View>
            {checkResult() ? <Notice text={checkResult()} tone="info" /> : null}
          </GroupSection>
        ) : null}

        {/* TAB 6: Active Connections */}
        {tab() === "connections" ? (
          <GroupSection
            title={`活动连接（${conns().length}）`}
            subtitle={`累计上传 ${formatBytes(snap()?.up_total ?? 0)} · 下载 ${formatBytes(snap()?.down_total ?? 0)}`}
          >
            {conns().length === 0 ? (
              <Text style={{ fontSize: 13, color: pal().textSecondary }}>暂无活动连接。</Text>
            ) : (
              <View style={{ gap: S.xs }}>
                {conns().slice(0, 50).map((c: any) => (
                  <View
                    style={{
                      flexDirection: "row",
                      justifyContent: "space-between",
                      alignItems: "center",
                      padding: 10,
                      borderRadius: R.md,
                      backgroundColor: pal().bgCanvas,
                      gap: 8,
                    }}
                  >
                    <View style={{ flexShrink: 1, gap: 2 }}>
                      <Text style={{ fontSize: 13, fontWeight: "600", color: pal().textPrimary }}>
                        {c.metadata?.host || c.metadata?.destinationIP || "unknown"}:{c.metadata?.destinationPort ?? ""}
                      </Text>
                      <Text
                        style={{
                          fontSize: 11,
                          color: pal().textSecondary,
                          fontVariant: ["tabular-nums"],
                        }}
                      >
                        规则 {c.rule} · {(c.chains ?? []).join(" → ")} · ↑{formatBytes(c.upload ?? 0)} ↓{formatBytes(c.download ?? 0)}
                      </Text>
                    </View>
                    <ActionButton
                      label="断开"
                      variant="danger"
                      small
                      onPress={async () => {
                        await api.vpnCloseConnection(c.id);
                        await refreshAll();
                      }}
                    />
                  </View>
                ))}
              </View>
            )}
          </GroupSection>
        ) : null}

        {/* TAB 7: Logs */}
        {tab() === "logs" ? (
          <GroupSection
            title="内核运行日志"
            right={
              <ActionButton
                label="清空日志"
                variant="ghost"
                small
                onPress={async () => {
                  await api.vpnClearLogs();
                  logs.set([]);
                }}
              />
            }
          >
            <CodeArea
              label={`最近 ${logs().length} 条`}
              readonly
              height={240}
              value={
                logs().length === 0
                  ? "暂无日志"
                  : logs()
                      .map((l) => `[${l.level.toUpperCase()}] ${l.message}`)
                      .join("\n")
              }
            />
          </GroupSection>
        ) : null}
      </View>
    </Scroll>
  );
}
