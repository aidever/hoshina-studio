import { effect, platform, Scroll, signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";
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
import { formatBytes, formatRate, R, S, usePalette as pal } from "../theme";

type VpnTab = "nodes" | "p2p" | "nfrp" | "failover" | "check" | "connections" | "logs";

export function VpnPage(props: { onGoSubscriptions?: () => void }) {
  const tab = signal<VpnTab>("nodes");
  const snap = signal<VpnSnapshot | null>(null);
  const prefs = signal<VpnPreferences | null>(null);
  const platStatus = signal<PlatformStatus | null>(null);
  const groups = signal<VpnGroup[]>([]);
  const logs = signal<VpnLog[]>([]);
  const conns = signal<any[]>([]);
  const profiles = signal<Profile[]>([]);
  const sources = signal<Subscription[]>([]);

  const selectedKind = signal<string>("profile");
  const selectedId = signal<string>("default");
  const quickPaste = signal("");
  const testingGroup = signal<string | null>(null);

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

      // Keep sensible default selection
      if (s.selection) {
        selectedKind.set(s.selection.kind);
        selectedId.set(s.selection.id);
      } else if (profs.some((x) => x.id === "default")) {
        selectedKind.set("profile");
        selectedId.set("default");
      } else if (profs.length > 0) {
        selectedKind.set("profile");
        selectedId.set(profs[0].id);
      } else if (srcs.length > 0) {
        selectedKind.set("subscription");
        selectedId.set(srcs[0].id);
      } else {
        selectedKind.set("direct");
        selectedId.set("direct");
      }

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
    } catch {}
  }

  effect(() => {
    refreshAll();
    loadConfigs();
    const timer = setInterval(refreshAll, 3500);
    return () => clearInterval(timer);
  });

  async function handleQuickImportAndConnect() {
    const raw = quickPaste().trim();
    if (!raw) {
      showNotice("请先粘贴至少一条订阅链接", "err");
      return;
    }
    busy.set(true);
    try {
      const res = await api.quickImportSubscriptions(raw, true);
      quickPaste.set("");
      const okCount = res.imported.length + res.refreshed.length;
      if (okCount > 0) {
        const failPart = res.failed.length ? `（${res.failed.length} 条失败）` : "";
        showNotice(`已导入 ${okCount} 个订阅并自动连接${failPart}`, "ok");
      } else if (res.failed.length > 0) {
        showNotice(`导入失败：${res.failed[0].error}`, "err");
      }
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "导入失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function startVpn(override?: { kind: string; id: string }) {
    busy.set(true);
    try {
      const target = override ?? { kind: selectedKind(), id: selectedId() };
      const s = await api.vpnStart({
        kind: target.kind,
        id: target.id,
        tun: false,
      });
      snap.set(s);
      showNotice(`代理已连接（本地端口 :${s.mixed_port ?? 7890}）`, "ok");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "连接失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function stopVpn() {
    busy.set(true);
    try {
      const s = await api.vpnStop();
      snap.set(s);
      showNotice("代理已断开", "info");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "断开失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function switchProxyMode(mode: "rule" | "global" | "direct") {
    try {
      const s = await api.vpnSetMode(mode);
      snap.set(s);
      showNotice(
        mode === "rule" ? "已切换为规则分流" : mode === "global" ? "已切换为全局代理" : "已切换为全部直连",
        "ok",
      );
    } catch (e: any) {
      showNotice(e?.message ?? "切换模式失败", "err");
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
      showNotice("设置已更新", "ok");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "保存失败", "err");
    }
  }

  async function selectNode(group: string, node: string) {
    try {
      await api.vpnChooseNode(group, node);
      showNotice(`已切换至 ${node}`, "ok");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "切换节点失败", "err");
    }
  }

  async function testNodeDelay(name: string) {
    delayMap.update((m) => ({ ...m, [name]: { text: "..." } }));
    try {
      const res = await api.vpnTestDelay(name);
      delayMap.update((m) => ({
        ...m,
        [name]:
          res.ok && res.delay != null
            ? { text: `${res.delay} ms`, ms: res.delay }
            : { text: "超时" },
      }));
    } catch {
      delayMap.update((m) => ({ ...m, [name]: { text: "超时" } }));
    }
  }

  async function testGroupDelays(g: VpnGroup) {
    if (testingGroup()) return;
    testingGroup.set(g.name);
    try {
      const targets = g.all.filter((n) => n !== "DIRECT" && n !== "REJECT");
      for (let i = 0; i < targets.length; i += 6) {
        const batch = targets.slice(i, i + 6);
        await Promise.all(batch.map((name) => testNodeDelay(name)));
      }
    } finally {
      testingGroup.set(null);
    }
  }

  async function runCheck() {
    checkResult.set("测试中...");
    try {
      const res = await api.vpnCheck(checkUrl());
      if (res.ok) {
        checkResult.set(`连通正常：HTTP ${res.status}（${res.latency_ms} ms）`);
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
        showNotice("智能双通道切换已启动", "ok");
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
  const hasAnySub = () => sources().length > 0 || profiles().length > 0;
  const activeName = () => {
    if (snap()?.subscription_name) return snap()!.subscription_name!;
    if (selectedKind() === "profile") {
      return profiles().find((x) => x.id === selectedId())?.name ?? "默认聚合订阅";
    }
    if (selectedKind() === "subscription") {
      return sources().find((x) => x.id === selectedId())?.name ?? selectedId();
    }
    return "内置直连模式";
  };

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 960 }}>
        <PageHeader
          title="代理"
          subtitle={isRunning() ? `当前使用：${activeName()}` : "开箱即用 · 导入订阅后一键连接"}
          right={
            <View style={{ flexDirection: "row", gap: S.xs, alignItems: "center", flexWrap: "wrap" }}>
              <Badge
                dot
                label={isRunning() ? "已连接" : "未连接"}
                tone={isRunning() ? "ok" : "muted"}
              />
              {platform.os === "android" ? (
                <Badge
                  dot
                  label={
                    platStatus()?.android_bridge.tun_fd_attached
                      ? "VPN 接管中"
                      : `本地端口 ${snap()?.mixed_port ? `:${snap()!.mixed_port}` : "待命"}`
                  }
                  tone={platStatus()?.android_bridge.tun_fd_attached ? "ok" : "info"}
                />
              ) : (
                <Badge
                  dot
                  label={platStatus()?.system_proxy_active ? "系统代理已开" : "系统代理关闭"}
                  tone={platStatus()?.system_proxy_active ? "ok" : "muted"}
                />
              )}
            </View>
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}
        {snap()?.error ? <Notice text={`错误：${snap()!.error}`} tone="err" /> : null}

        {/* First-Run Zero-Config Quick Onboarding (only when user has no subscriptions yet) */}
        {!hasAnySub() ? (
          <GroupSection
            title="快速开始"
            subtitle="粘贴一条或多条订阅链接（每行一个），自动导入、聚合节点并启动代理"
          >
            <Input
              value={quickPaste()}
              multiline
              placeholder={"https://example.com/sub?token=...\n支持一次粘贴多条订阅链接，无需填名称或 ID"}
              onChange={(e) => quickPaste.set(e.value)}
              style={{
                backgroundColor: pal().bgInput,
                borderWidth: 1,
                borderColor: pal().borderStrong,
                borderRadius: R.md,
                padding: 12,
                minHeight: 84,
                fontSize: 14,
                color: pal().textPrimary,
              }}
            />
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "center" }}>
              <ActionButton
                label="导入并立即连接"
                variant="primary"
                disabled={busy()}
                onPress={handleQuickImportAndConnect}
              />
              <ActionButton
                label="仅直连启动"
                variant="ghost"
                disabled={busy()}
                onPress={() => startVpn({ kind: "direct", id: "direct" })}
              />
            </View>
          </GroupSection>
        ) : null}

        {/* Primary Calm Connection Control Card */}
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
            <View style={{ flexDirection: "row", gap: S.xs, alignItems: "center", flexWrap: "wrap" }}>
              {isRunning() ? (
                <ActionButton
                  label="断开连接"
                  variant="danger"
                  disabled={busy()}
                  onPress={stopVpn}
                />
              ) : (
                <ActionButton
                  label="一键连接"
                  variant="primary"
                  disabled={busy()}
                  onPress={() => startVpn()}
                />
              )}
              {props.onGoSubscriptions && hasAnySub() ? (
                <ActionButton
                  label="管理订阅"
                  variant="ghost"
                  onPress={props.onGoSubscriptions}
                />
              ) : null}
            </View>

            <View style={{ flexDirection: "row", gap: S.md, alignItems: "center", flexWrap: "wrap" }}>
              <SegmentedControl<"rule" | "global" | "direct">
                items={[
                  { id: "rule", label: "规则" },
                  { id: "global", label: "全局" },
                  { id: "direct", label: "直连" },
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

          {isRunning() ? (
            <>
              <Hairline />
              <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                <MetricTile
                  label="上传"
                  value={formatRate(snap()!.up_rate)}
                  sub={`累计 ${formatBytes(snap()!.up_total)}`}
                />
                <MetricTile
                  label="下载"
                  value={formatRate(snap()!.down_rate)}
                  sub={`累计 ${formatBytes(snap()!.down_total)}`}
                />
                <MetricTile
                  label="本地代理端口"
                  value={`:${snap()?.mixed_port ?? 7890}`}
                  accent
                  sub={`${snap()?.active_connections ?? 0} 个连接`}
                />
              </View>
            </>
          ) : null}
        </GroupSection>

        {/* Sub-navigation: Clean everyday tabs (+ optional P2P/FRP only when enabled) */}
        <SubTabs<VpnTab>
          active={tab()}
          onSelect={(id) => tab.set(id)}
          items={
            prefs()?.enable_tunnel_suite
              ? [
                  { id: "nodes", label: "节点" },
                  { id: "p2p", label: "EasyTier P2P" },
                  { id: "nfrp", label: "NFrp 回退" },
                  { id: "failover", label: "智能切换" },
                  { id: "check", label: "测速" },
                  { id: "connections", label: "连接" },
                  { id: "logs", label: "日志" },
                ]
              : [
                  { id: "nodes", label: "节点" },
                  { id: "check", label: "连通性" },
                  { id: "connections", label: "连接" },
                  { id: "logs", label: "日志" },
                ]
          }
        />

        {/* TAB 1: Nodes (Primary Everyday View) */}
        {tab() === "nodes" ? (
          <GroupSection
            title="节点选择"
            subtitle="点选即可切换，支持整组一键测速"
          >
            {groups().length === 0 ? (
              <Text style={{ fontSize: 13, color: pal().textSecondary, paddingVertical: 6 }}>
                {isRunning()
                  ? "当前为直连模式或未包含策略组；导入订阅后即可自动生成节点分组。"
                  : "点击上方「一键连接」即可选择节点并测速。"}
              </Text>
            ) : (
              <View style={{ gap: S.md }}>
                {groups().map((g) => (
                  <View
                    style={{
                      backgroundColor: pal().bgCanvas,
                      borderRadius: R.md,
                      padding: S.sm,
                      gap: S.sm,
                    }}
                  >
                    <View
                      style={{
                        flexDirection: "row",
                        justifyContent: "space-between",
                        alignItems: "center",
                        flexWrap: "wrap",
                        gap: 8,
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                        <Text style={{ fontSize: 15, fontWeight: "600", color: pal().textPrimary }}>
                          {g.name}
                        </Text>
                        <Badge dot label={g.now ?? "—"} tone="info" />
                      </View>
                      <ActionButton
                        label={testingGroup() === g.name ? "测速中..." : "一键测速"}
                        variant="ghost"
                        small
                        disabled={testingGroup() !== null}
                        onPress={() => testGroupDelays(g)}
                      />
                    </View>
                    <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                      {g.all.map((member) => {
                        const active = g.now === member;
                        const d = delayMap()[member];
                        const delayColor =
                          d?.ms != null
                            ? d.ms < 150
                              ? pal().okFg
                              : d.ms < 400
                                ? pal().warnFg
                                : pal().errFg
                            : pal().textTertiary;
                        return (
                          <Button
                            disabled={!g.selectable}
                            onPress={() => selectNode(g.name, member)}
                            style={{
                              backgroundColor: active ? pal().accentSoft : pal().bgElevated,
                              borderWidth: 1,
                              borderColor: active ? pal().accent : pal().borderSubtle,
                              borderRadius: R.md,
                              paddingHorizontal: 12,
                              paddingVertical: 8,
                              minHeight: 38,
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 8,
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
                                  color: delayColor,
                                  fontVariant: ["tabular-nums"],
                                }}
                              >
                                {d.text}
                              </Text>
                            ) : null}
                          </Button>
                        );
                      })}
                    </View>
                  </View>
                ))}
              </View>
            )}
          </GroupSection>
        ) : null}

        {/* TAB 2: EasyTier P2P (Only shown when explicitly enabled in Settings) */}
        {tab() === "p2p" && p2pCfg() ? (
          <GroupSection
            title="EasyTier P2P 通道"
            subtitle="公共 STUN / 中继直连内网，零 Root 纯用户态"
            right={
              <Badge
                dot
                label={
                  p2pStatus()?.state === "running"
                    ? p2pStatus()!.p2p_connected
                      ? "P2P 直连在线"
                      : "等待对端"
                    : "未启动"
                }
                tone={p2pStatus()?.p2p_connected ? "ok" : "muted"}
              />
            }
          >
            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap", alignItems: "center" }}>
              <SegmentedControl<"exit_node" | "client">
                items={[
                  { id: "exit_node", label: "内网出口端" },
                  { id: "client", label: "随身客户端" },
                ]}
                value={(p2pCfg()!.role as "exit_node" | "client") || "exit_node"}
                onChange={(r) => p2pCfg.update((c) => (c ? { ...c, role: r } : c))}
              />
              <ToggleChip
                label="开机自启"
                checked={p2pCfg()!.auto_start}
                onToggle={(v) => p2pCfg.update((c) => (c ? { ...c, auto_start: v, enabled: true } : c))}
              />
            </View>
            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="网络名称"
                value={p2pCfg()!.network_name}
                onChange={(v) => p2pCfg.update((c) => (c ? { ...c, network_name: v } : c))}
              />
              <TextField
                label="网络密钥"
                value={p2pCfg()!.network_secret}
                masked
                onChange={(v) => p2pCfg.update((c) => (c ? { ...c, network_secret: v } : c))}
              />
              <TextField
                label="本机虚拟 IP"
                value={p2pCfg()!.virtual_ip}
                placeholder="10.144.144.1"
                onChange={(v) => p2pCfg.update((c) => (c ? { ...c, virtual_ip: v } : c))}
              />
            </View>
            <DisclosureSection title="更多 P2P 参数（主机名 / 端口 / 公共节点）">
              <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
                <TextField
                  label="节点主机名"
                  value={p2pCfg()!.hostname}
                  onChange={(v) => p2pCfg.update((c) => (c ? { ...c, hostname: v } : c))}
                />
                <TextField
                  label="出口目标虚拟 IP"
                  value={p2pCfg()!.target_virtual_ip}
                  onChange={(v) => p2pCfg.update((c) => (c ? { ...c, target_virtual_ip: v } : c))}
                />
                <TextField
                  label="桥接端口"
                  value={String(p2pCfg()!.bridge_port)}
                  onChange={(v) =>
                    p2pCfg.update((c) => (c ? { ...c, bridge_port: Number(v) || 18388 } : c))
                  }
                />
                <TextField
                  label="本地 SOCKS5 端口"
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
            </DisclosureSection>
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton label="保存并启动 P2P" variant="primary" disabled={busy()} onPress={() => saveP2p(true)} />
              <ActionButton label="停止 P2P" variant="danger" disabled={busy() || p2pStatus()?.state !== "running"} onPress={stopP2p} />
              <ActionButton
                label="生成 Clash 片段"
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
            {p2pClient() ? (
              <View style={{ gap: S.xs }}>
                <SectionTitle
                  title="Clash Fallback 配置片段"
                  right={
                    <CopyButton
                      text={`${p2pClient()!.clash_proxy_yaml}\n${p2pClient()!.failover_group_yaml}`}
                      label="复制 YAML"
                      small
                    />
                  }
                />
                <CodeArea
                  label="Clash YAML"
                  value={`${p2pClient()!.clash_proxy_yaml}\n${p2pClient()!.failover_group_yaml}`}
                  readonly
                  height={150}
                />
              </View>
            ) : null}
          </GroupSection>
        ) : null}

        {/* TAB 3: NFrp Fallback */}
        {tab() === "nfrp" && nfrpCfg() ? (
          <GroupSection
            title="NFrp 回退隧道"
            subtitle="P2P 不可达时自动兜底"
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
                label="服务端地址"
                value={nfrpCfg()!.server_addr}
                placeholder="frp.example.com"
                onChange={(v) => nfrpCfg.update((c) => (c ? { ...c, server_addr: v } : c))}
              />
              <TextField
                label="端口"
                value={String(nfrpCfg()!.server_port)}
                onChange={(v) =>
                  nfrpCfg.update((c) => (c ? { ...c, server_port: Number(v) || 7000 } : c))
                }
              />
              <TextField
                label="Token"
                value={nfrpCfg()!.token}
                masked
                onChange={(v) => nfrpCfg.update((c) => (c ? { ...c, token: v } : c))}
              />
            </View>
            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="公网端口"
                value={String(nfrpCfg()!.remote_port)}
                onChange={(v) =>
                  nfrpCfg.update((c) => (c ? { ...c, remote_port: Number(v) || 18388 } : c))
                }
              />
              <TextField
                label="本地端口"
                value={String(nfrpCfg()!.local_port)}
                onChange={(v) =>
                  nfrpCfg.update((c) => (c ? { ...c, local_port: Number(v) || 18388 } : c))
                }
              />
            </View>
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton label="保存并启动 NFrp" variant="primary" disabled={busy()} onPress={() => saveNfrp(true)} />
              <ActionButton label="停止 NFrp" variant="danger" disabled={busy() || nfrpStatus()?.state === "stopped"} onPress={stopNfrp} />
            </View>
            {nfrpStatus()?.error ? <Notice text={`NFrp 状态：${nfrpStatus()!.error}`} tone="err" /> : null}
          </GroupSection>
        ) : null}

        {/* TAB 4: Failover */}
        {tab() === "failover" && foCfg() ? (
          <GroupSection
            title="智能双通道切换"
            subtitle="优先 P2P 直连，不可达时自动切至 NFrp"
            right={
              <Badge
                dot
                label={`当前：${(foStatus()?.active_path ?? "stopped").toUpperCase()}`}
                tone={foStatus()?.active_path === "p2p" ? "ok" : foStatus()?.active_path === "nfrp" ? "warn" : "muted"}
              />
            }
          >
            <SegmentedControl<"auto" | "p2p" | "nfrp">
              items={[
                { id: "auto", label: "自动优先 P2P" },
                { id: "p2p", label: "强制 P2P" },
                { id: "nfrp", label: "强制 NFrp" },
              ]}
              value={(foCfg()!.mode as "auto" | "p2p" | "nfrp") || "auto"}
              onChange={(m) => switchFailoverMode(m)}
            />
            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
              <TextField
                label="本地入口端口"
                value={String(foCfg()!.listen_port)}
                onChange={(v) => foCfg.update((c) => (c ? { ...c, listen_port: Number(v) || 18390 } : c))}
              />
              <TextField
                label="P2P 目标"
                value={foCfg()!.p2p_target}
                placeholder="10.144.144.1:18388"
                onChange={(v) => foCfg.update((c) => (c ? { ...c, p2p_target: v } : c))}
              />
              <TextField
                label="NFrp 目标"
                value={foCfg()!.nfrp_target}
                placeholder="frp.example.com:18388"
                onChange={(v) => foCfg.update((c) => (c ? { ...c, nfrp_target: v } : c))}
              />
            </View>
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton label="启动智能切换" variant="primary" disabled={busy()} onPress={() => saveFailover(true)} />
              <ActionButton
                label="停止"
                variant="danger"
                disabled={busy() || foStatus()?.state !== "running"}
                onPress={async () => {
                  foStatus.set(await api.failoverStop());
                  showNotice("智能双通道切换已停止", "info");
                }}
              />
            </View>
          </GroupSection>
        ) : null}

        {/* TAB 5: Quick Connectivity Check */}
        {tab() === "check" ? (
          <GroupSection title="连通性测试" subtitle="通过当前代理测试网页访问延迟">
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "flex-end" }}>
              <TextField
                label="测试网址"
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
            subtitle={`累计 ↑${formatBytes(snap()?.up_total ?? 0)} · ↓${formatBytes(snap()?.down_total ?? 0)}`}
          >
            {conns().length === 0 ? (
              <Text style={{ fontSize: 13, color: pal().textSecondary }}>暂无活动连接。</Text>
            ) : (
              <View style={{ gap: S.xs }}>
                {conns().slice(0, 40).map((c: any) => (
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
                      <Text style={{ fontSize: 11, color: pal().textSecondary, fontVariant: ["tabular-nums"] }}>
                        {(c.chains ?? []).join(" → ")} · ↑{formatBytes(c.upload ?? 0)} ↓{formatBytes(c.download ?? 0)}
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
            title="运行日志"
            right={
              <ActionButton
                label="清空"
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
              height={220}
              value={
                logs().length === 0
                  ? "暂无日志"
                  : logs().map((l) => `[${l.level.toUpperCase()}] ${l.message}`).join("\n")
              }
            />
          </GroupSection>
        ) : null}

        {/* Quiet Collapsible: Switch active config / kernel switches */}
        <DisclosureSection
          title="切换运行配置与内核选项"
          subtitle="默认自动使用「默认聚合订阅」，需要时可手动切换或调整局域网共享"
          badge={<Badge label={activeName()} tone="muted" />}
        >
          <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
            {profiles().map((prof) => (
              <ToggleChip
                label={prof.name}
                checked={selectedKind() === "profile" && selectedId() === prof.id}
                onToggle={() => {
                  selectedKind.set("profile");
                  selectedId.set(prof.id);
                  startVpn({ kind: "profile", id: prof.id });
                }}
              />
            ))}
            {sources().map((s) => (
              <ToggleChip
                label={s.name}
                checked={selectedKind() === "subscription" && selectedId() === s.id}
                onToggle={() => {
                  selectedKind.set("subscription");
                  selectedId.set(s.id);
                  startVpn({ kind: "subscription", id: s.id });
                }}
              />
            ))}
            <ToggleChip
              label="内置直连"
              checked={selectedKind() === "direct"}
              onToggle={() => {
                selectedKind.set("direct");
                selectedId.set("direct");
                startVpn({ kind: "direct", id: "direct" });
              }}
            />
          </View>
          {prefs() ? (
            <View style={{ backgroundColor: pal().bgCanvas, borderRadius: R.md, overflow: "hidden" }}>
              <SettingRow
                label="允许局域网设备连接"
                divider
                control={
                  <NativeSwitch
                    label="允许局域网共享"
                    checked={prefs()!.allow_lan}
                    onChange={(v) => savePrefsPatch({ allow_lan: v })}
                  />
                }
              />
              <SettingRow
                label="允许入站访问回环 (127.0.0.1)"
                hint="仅本机内网桥接场景需开启"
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
      </View>
    </Scroll>
  );
}
