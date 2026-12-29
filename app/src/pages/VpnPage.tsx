import { effect, platform, Scroll, signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";
import {
  api,
  type PlatformStatus,
  type Profile,
  type Subscription,
  type TunnelPairInfo,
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
  SegmentedControl,
  SettingRow,
  SubTabs,
  TextField,
  ToggleChip,
} from "../components/Ui";
import { formatBytes, formatRate, MONO_FONT, pal, R, S } from "../theme";

type VpnTab = "nodes" | "home" | "check" | "connections" | "logs";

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

  // Zero-config Home-Tunnel Pairing state
  const tunnelInfo = signal<TunnelPairInfo | null>(null);
  const p2pPeersInput = signal("");
  const nfrpUriInput = signal("");
  const joinCodeInput = signal("");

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
      const [s, pr, ps, profs, srcs, tInfo, p2pCfg] = await Promise.all([
        api.vpnStatus(),
        api.vpnPreferences(),
        api.platformStatus().catch(() => null),
        api.listProfiles().catch(() => [] as Profile[]),
        api.listSources().catch(() => [] as Subscription[]),
        api.tunnelPairCode().catch(() => null),
        api.p2pGetConfig().catch(() => null),
      ]);
      snap.set(s);
      prefs.set(pr);
      if (ps) platStatus.set(ps);
      profiles.set(profs);
      sources.set(srcs);
      if (tInfo) tunnelInfo.set(tInfo);
      if (p2pCfg && !p2pPeersInput() && p2pCfg.public_peers.length > 0) {
        p2pPeersInput.set(p2pCfg.public_peers.join(", "));
      }

      if (!pr.enable_tunnel_suite && tab() === "home") {
        tab.set("nodes");
      }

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

  effect(() => {
    refreshAll();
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

  async function hostHomeTunnel() {
    busy.set(true);
    try {
      const peers = p2pPeersInput()
        .split(/[\s,;]+/)
        .map((x) => x.trim())
        .filter(Boolean);
      const info = await api.tunnelHost(
        nfrpUriInput(),
        true,
        peers.length > 0 ? peers : undefined,
      );
      tunnelInfo.set(info);
      showNotice("回家通道已一键开启，直接复制配对码到手机或外出电脑即可连接", "ok");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "开启回家通道失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function joinHomeTunnel() {
    const code = joinCodeInput().trim();
    if (!code) {
      showNotice("请粘贴从家里设备复制的配对码", "err");
      return;
    }
    busy.set(true);
    try {
      const info = await api.tunnelJoin(code, true);
      tunnelInfo.set(info);
      joinCodeInput.set("");
      showNotice("已加入回家网络（P2P 直连优先，失败自动切 NFrp）", "ok");
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "加入回家网络失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function stopHomeTunnel() {
    busy.set(true);
    try {
      tunnelInfo.set(await api.tunnelStopAll());
      showNotice("回家通道已停止", "info");
    } catch (e: any) {
      showNotice(e?.message ?? "停止失败", "err");
    } finally {
      busy.set(false);
    }
  }

  async function switchFailoverMode(mode: "auto" | "p2p" | "nfrp") {
    try {
      await api.failoverSwitch(mode);
      showNotice(
        mode === "auto"
          ? "已切回自动优先 P2P"
          : mode === "p2p"
            ? "已锁定仅走 P2P 直连"
            : "已锁定仅走 NFrp 兜底",
        "ok",
      );
      await refreshAll();
    } catch (e: any) {
      showNotice(e?.message ?? "切换策略失败", "err");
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

        {/* First-Run Zero-Config Quick Onboarding */}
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

        {/* Sub-navigation: Everyday tabs + single unified Home-Tunnel tab when enabled */}
        <SubTabs<VpnTab>
          active={tab()}
          onSelect={(id) => tab.set(id)}
          items={
            prefs()?.enable_tunnel_suite
              ? [
                  { id: "nodes", label: "节点" },
                  { id: "home", label: "回家通道" },
                  { id: "check", label: "连通性" },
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

        {/* TAB 1: Nodes */}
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

        {/* TAB 2: Zero-Config Home-Tunnel Pairing (replaces 15+ manual P2P/NFrp/Failover inputs!) */}
        {tab() === "home" ? (
          <View style={{ gap: S.md }}>
            <GroupSection
              title="一键回家通道（P2P 直连优先 · NFrp 自动兜底）"
              subtitle="无需手填 IP、端口或 STUN 参数：家里设备点一次生成配对码，随身设备粘贴即连"
              right={
                <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
                  <Badge
                    dot
                    label={
                      tunnelInfo()?.p2p_status.state === "running"
                        ? tunnelInfo()!.p2p_status.p2p_connected
                          ? "P2P 直连在线"
                          : "等待配对设备"
                        : "未启动"
                    }
                    tone={tunnelInfo()?.p2p_status.p2p_connected ? "ok" : "muted"}
                  />
                  {tunnelInfo()?.failover_status.state === "running" ? (
                    <Badge
                      dot
                      label={`当前通道：${tunnelInfo()!.failover_status.active_path.toUpperCase()}`}
                      tone={tunnelInfo()!.failover_status.active_path === "p2p" ? "ok" : "warn"}
                    />
                  ) : null}
                </View>
              }
            >
              <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "center" }}>
                <ActionButton
                  label="本机作为家里入口（一键开启）"
                  variant="primary"
                  disabled={busy()}
                  onPress={hostHomeTunnel}
                />
                {tunnelInfo()?.pair_code ? (
                  <CopyButton text={tunnelInfo()!.pair_code} label="复制回家配对码" />
                ) : null}
                {tunnelInfo()?.clash_snippet ? (
                  <CopyButton
                    text={`${tunnelInfo()!.clash_snippet.clash_proxy_yaml}\n${tunnelInfo()!.clash_snippet.failover_group_yaml}`}
                    label="复制 Clash 回家节点"
                  />
                ) : null}
                {tunnelInfo()?.p2p_status.state === "running" ||
                tunnelInfo()?.failover_status.state === "running" ? (
                  <ActionButton
                    label="停止回家通道"
                    variant="danger"
                    disabled={busy()}
                    onPress={stopHomeTunnel}
                  />
                ) : null}
              </View>

              {tunnelInfo()?.pair_code ? (
                <Text
                  style={{
                    fontSize: 11,
                    color: pal().textTertiary,
                    fontFamily: MONO_FONT,
                  }}
                >
                  配对码就绪：{tunnelInfo()!.pair_code.slice(0, 44)}…（点上方「复制回家配对码」发给手机或笔记本）
                </Text>
              ) : null}

              <DisclosureSection
                title="可选：配置 EasyTier 中继节点与 NFrp 兜底服务器"
                subtitle="用于跨 NAT 发现对端（EasyTier 共享/自建节点）或在 P2P 打洞失败时自动回退（NFrp）"
              >
                <View style={{ gap: S.xs }}>
                  <TextField
                    label="EasyTier 公共/自建中继节点（多个用逗号分隔）"
                    value={p2pPeersInput()}
                    placeholder="tcp://your-peer.example.com:11010, udp://your-peer.example.com:11010"
                    onChange={(v) => p2pPeersInput.set(v)}
                  />
                  <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "flex-end" }}>
                    <TextField
                      label="NFrp 服务器地址"
                      value={nfrpUriInput()}
                      placeholder="frp://token@frp.example.com:7000/18388"
                      onChange={(v) => nfrpUriInput.set(v)}
                    />
                    <ActionButton
                      label="应用并更新配对码"
                      variant="primary"
                      small
                      disabled={busy()}
                      onPress={hostHomeTunnel}
                    />
                  </View>
                </View>
              </DisclosureSection>
            </GroupSection>

            <GroupSection
              title="随身设备加入回家网络"
              subtitle="粘贴家里设备复制的配对码，一键配齐 EasyTier P2P 与自动回退"
            >
              <Input
                value={joinCodeInput()}
                placeholder="粘贴 hoshina-pair://v1/..."
                onChange={(e) => joinCodeInput.set(e.value)}
                style={{
                  backgroundColor: pal().bgInput,
                  borderWidth: 1,
                  borderColor: pal().borderStrong,
                  borderRadius: R.md,
                  padding: 12,
                  minHeight: 44,
                  fontSize: 13,
                  color: pal().textPrimary,
                }}
              />
              <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap", alignItems: "center", justifyContent: "space-between" }}>
                <ActionButton
                  label="一键加入回家网络"
                  variant="primary"
                  disabled={busy()}
                  onPress={joinHomeTunnel}
                />
                {tunnelInfo()?.failover_status ? (
                  <SegmentedControl<"auto" | "p2p" | "nfrp">
                    compact
                    items={[
                      { id: "auto", label: "自动优先 P2P" },
                      { id: "p2p", label: "仅 P2P" },
                      { id: "nfrp", label: "仅 NFrp" },
                    ]}
                    value={(tunnelInfo()!.failover_status.mode as "auto" | "p2p" | "nfrp") || "auto"}
                    onChange={(m) => switchFailoverMode(m)}
                  />
                ) : null}
              </View>
            </GroupSection>
          </View>
        ) : null}

        {/* TAB 3: Quick Connectivity Check */}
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

        {/* TAB 4: Active Connections */}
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

        {/* TAB 5: Logs */}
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

        {/* Quiet Collapsible: Switch active config / LAN sharing */}
        <DisclosureSection
          title="切换运行配置与局域网共享"
          subtitle="默认自动使用「默认聚合订阅」，需要时可手动切换"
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
                hint="同 Wi-Fi 下的手机/电视可直接共享本机代理"
                control={
                  <NativeSwitch
                    label="允许局域网共享"
                    checked={prefs()!.allow_lan}
                    onChange={(v) => savePrefsPatch({ allow_lan: v })}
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
