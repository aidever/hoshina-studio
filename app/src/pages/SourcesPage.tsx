import { effect, Scroll, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import {
  api,
  apiBaseUrl,
  type Profile,
  type RulePresets,
  type Settings,
  type Subscription,
} from "../api";
import {
  ActionButton,
  Badge,
  CopyButton,
  DisclosureSection,
  GroupSection,
  Hairline,
  NativeSwitch,
  Notice,
  PageHeader,
  SettingRow,
} from "../components/Ui";
import { formatBytes, MONO_FONT, pal, R, S } from "../theme";

export function SourcesPage(props: {
  onOpenEditor?: (profile: Profile | null) => void;
  onOpenPublications?: () => void;
  onGoVpn?: () => void;
}) {
  const items = signal<Subscription[]>([]);
  const defaultProfile = signal<Profile | null>(null);
  const settings = signal<Settings | null>(null);
  const presets = signal<RulePresets | null>(null);
  const pasteText = signal("");
  const previewNodes = signal<{ name: string; nodes: any[] } | null>(null);
  const busy = signal(false);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);

  async function load() {
    try {
      const [subs, profs, s, rp] = await Promise.all([
        api.listSources(),
        api.listProfiles().catch(() => [] as Profile[]),
        api.getSettings().catch(() => null),
        api.getRulePresets().catch(() => null),
      ]);
      items.set(subs);
      defaultProfile.set(profs.find((x) => x.id === "default") ?? profs[0] ?? null);
      if (s) settings.set(s);
      if (rp) presets.set(rp);
    } catch (e: any) {
      notice.set({ text: e?.message ?? "加载订阅失败", tone: "err" });
    }
  }

  effect(() => {
    load();
  });

  function defaultSubUrl(): string {
    const prof = defaultProfile();
    if (!prof) return "";
    const base = settings()?.base_url?.trim() || apiBaseUrl();
    const tokenPart = prof.subscription_token
      ? `?token=${encodeURIComponent(prof.subscription_token)}`
      : "";
    return `${base}/sub/${encodeURIComponent(prof.id)}${tokenPart}`;
  }

  async function updatePreset(patch: Partial<RulePresets>) {
    const cur = presets();
    if (!cur) return;
    const next: RulePresets = { ...cur, ...patch };
    presets.set(next);
    try {
      const saved = await api.saveRulePresets(next);
      presets.set(saved);
      notice.set({ text: "分流与分组规则已自动更新并生效", tone: "ok" });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "更新规则偏好失败", tone: "err" });
    }
  }

  async function quickImport() {
    const raw = pasteText().trim();
    if (!raw) {
      notice.set({ text: "请粘贴一条或多条订阅链接", tone: "err" });
      return;
    }
    busy.set(true);
    try {
      const res = await api.quickImportSubscriptions(raw, true);
      pasteText.set("");
      const okCount = res.imported.length + res.refreshed.length;
      if (okCount > 0) {
        const failMsg = res.failed.length ? `，${res.failed.length} 条导入失败` : "";
        notice.set({
          text: `已导入 ${okCount} 个订阅，默认对外订阅与代理已自动更新${failMsg}`,
          tone: "ok",
        });
      } else if (res.failed.length > 0) {
        notice.set({ text: `导入失败：${res.failed[0].error}`, tone: "err" });
      }
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "导入失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function useDefaultNow() {
    const prof = defaultProfile();
    if (!prof) return;
    busy.set(true);
    try {
      await api.vpnStart({ kind: "profile", id: prof.id, tun: false });
      notice.set({ text: "已切换并启动默认聚合订阅", tone: "ok" });
      props.onGoVpn?.();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "启动失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function refreshAll() {
    busy.set(true);
    try {
      await api.refreshAllSources();
      notice.set({ text: "全部订阅已更新到最新节点", tone: "ok" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "刷新失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function refreshOne(sub: Subscription) {
    busy.set(true);
    try {
      await api.refreshSource(sub.id);
      notice.set({ text: `${sub.name} 已更新`, tone: "ok" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "刷新失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function inspectNodes(sub: Subscription) {
    try {
      const nodes = await api.sourceNodes(sub.id);
      previewNodes.set({ name: sub.name, nodes });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "读取节点失败", tone: "err" });
    }
  }

  async function removeOne(sub: Subscription) {
    busy.set(true);
    try {
      await api.deleteSource(sub.id);
      notice.set({ text: `已删除 ${sub.name}`, tone: "info" });
      if (previewNodes()?.name === sub.name) previewNodes.set(null);
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "删除失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  const totalNodes = () => items().reduce((acc, s) => acc + (s.nodes_count || 0), 0);

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 960 }}>
        <PageHeader
          title="订阅"
          subtitle="粘贴订阅链接即可一键导入使用，并自动维护一条给所有设备共用的默认对外订阅"
          right={
            items().length > 0 ? (
              <ActionButton
                label="全部更新"
                variant="secondary"
                disabled={busy()}
                onPress={refreshAll}
              />
            ) : undefined
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        {/* 1. Zero-Friction One-Box Batch Import */}
        <GroupSection
          title="导入订阅"
          subtitle="直接粘贴一条或多条链接（每行一个），自动识别名称、定时更新并过滤无效提示节点"
        >
          <Input
            value={pasteText()}
            multiline
            placeholder={"https://example.com/sub?token=...\n支持一次粘贴多条订阅链接"}
            onChange={(e) => pasteText.set(e.value)}
            style={{
              backgroundColor: pal().bgInput,
              borderWidth: 1,
              borderColor: pal().borderStrong,
              borderRadius: R.md,
              padding: 12,
              minHeight: 82,
              fontSize: 14,
              color: pal().textPrimary,
            }}
          />
          <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "center" }}>
            <ActionButton
              label="导入并启用"
              variant="primary"
              disabled={busy()}
              onPress={quickImport}
            />
          </View>
        </GroupSection>

        {/* 2. Built-in Default Outbound Subscription */}
        {defaultProfile() ? (
          <GroupSection
            title="我的默认对外订阅（自带）"
            subtitle="自动聚合全部订阅并按下方开关生成分流与地区分组，可直接复制到其他设备导入"
            right={
              <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
                <Badge dot label={`${items().length} 个来源`} tone="ok" />
                <Badge label={`共 ${totalNodes()} 节点`} tone="info" />
              </View>
            }
          >
            <Text
              style={{
                fontSize: 12,
                color: pal().textSecondary,
                fontFamily: MONO_FONT,
              }}
            >
              {defaultSubUrl()}
            </Text>
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <CopyButton text={defaultSubUrl()} label="复制对外订阅链接" />
              <ActionButton
                label="在本机应用"
                variant="primary"
                disabled={busy()}
                onPress={useDefaultNow}
              />
              {props.onOpenPublications ? (
                <ActionButton
                  label="管理多个对外订阅"
                  variant="ghost"
                  onPress={props.onOpenPublications}
                />
              ) : null}
            </View>
          </GroupSection>
        ) : null}

        {/* 3. Visual Rule & Grouping Toggles (ZERO JS/JSON hand-writing!) */}
        {presets() ? (
          <DisclosureSection
            title="智能分流与分组偏好"
            subtitle="直接开关即可自动合成规则，无需手写 JS 脚本或 JSON 模板"
            badge={<Badge label="可视化配置" tone="info" />}
          >
            <View style={{ backgroundColor: pal().bgCanvas, borderRadius: R.md, overflow: "hidden" }}>
              <SettingRow
                label="自动测速选最快（⚡ 自动选择）"
                hint="每隔 5 分钟自动挑选延迟最低的可用节点"
                divider
                control={
                  <NativeSwitch
                    label="自动测速选最快"
                    checked={presets()!.auto_speedtest}
                    onChange={(v) => updatePreset({ auto_speedtest: v })}
                  />
                }
              />
              <SettingRow
                label="自动按地区分组（港 / 日 / 新 / 台 / 美）"
                hint="按节点名自动归类为地区测速组"
                divider
                control={
                  <NativeSwitch
                    label="自动按地区分组"
                    checked={presets()!.region_groups}
                    onChange={(v) => updatePreset({ region_groups: v })}
                  />
                }
              />
              <SettingRow
                label="AI 服务与流媒体独立分流"
                hint="为 ChatGPT / Claude / Gemini 与 YouTube / Netflix 生成独立策略组"
                divider
                control={
                  <NativeSwitch
                    label="AI 与流媒体独立分流"
                    checked={presets()!.ai_media_groups}
                    onChange={(v) => updatePreset({ ai_media_groups: v })}
                  />
                }
              />
              <SettingRow
                label="国内常用网站直连"
                hint="微信、支付宝、淘宝、B站等国内域名不绕代理"
                divider
                control={
                  <NativeSwitch
                    label="国内常用网站直连"
                    checked={presets()!.china_direct}
                    onChange={(v) => updatePreset({ china_direct: v })}
                  />
                }
              />
              <SettingRow
                label="局域网与私有地址直连"
                hint="访问路由器、NAS 与公司内网不走代理"
                divider
                control={
                  <NativeSwitch
                    label="局域网直连"
                    checked={presets()!.lan_direct}
                    onChange={(v) => updatePreset({ lan_direct: v })}
                  />
                }
              />
              <SettingRow
                label="自动过滤流量与到期提示节点"
                hint="屏蔽「剩余流量」「套餐到期」「官网」等无效占位节点"
                divider
                control={
                  <NativeSwitch
                    label="过滤无效提示节点"
                    checked={presets()!.filter_info_nodes}
                    onChange={(v) => updatePreset({ filter_info_nodes: v })}
                  />
                }
              />
              <SettingRow
                label="拦截常见广告与追踪域名"
                control={
                  <NativeSwitch
                    label="拦截常见广告"
                    checked={presets()!.ad_block}
                    onChange={(v) => updatePreset({ ad_block: v })}
                  />
                }
              />
            </View>
            {props.onOpenEditor && defaultProfile() ? (
              <ActionButton
                label="编辑底层脚本源码（进阶）"
                variant="ghost"
                small
                onPress={() => props.onOpenEditor?.(defaultProfile())}
              />
            ) : null}
          </DisclosureSection>
        ) : null}

        {/* 4. Imported Subscriptions Grouped List */}
        <GroupSection title={`已导入订阅（${items().length}）`} padded={false}>
          {items().length === 0 ? (
            <View style={{ padding: S.lg, gap: 4 }}>
              <Text style={{ fontSize: 14, fontWeight: "600", color: pal().textPrimary }}>
                还没有导入任何订阅
              </Text>
              <Text style={{ fontSize: 13, color: pal().textSecondary }}>
                在上方粘贴你的订阅链接并点击「导入并启用」，即可立即开始使用。
              </Text>
            </View>
          ) : (
            <View>
              {items().map((sub, idx) => {
                const used = sub.traffic ? sub.traffic.upload + sub.traffic.download : 0;
                const pct =
                  sub.traffic && sub.traffic.total > 0
                    ? Math.min(100, Math.round((used / sub.traffic.total) * 100))
                    : null;
                return (
                  <View>
                    <View style={{ padding: S.md, gap: 8 }}>
                      <View
                        style={{
                          flexDirection: "row",
                          justifyContent: "space-between",
                          alignItems: "center",
                          flexWrap: "wrap",
                          gap: 8,
                        }}
                      >
                        <View style={{ flexDirection: "row", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                          <Text style={{ fontSize: 15, fontWeight: "600", color: pal().textPrimary }}>
                            {sub.name}
                          </Text>
                          <Badge
                            dot
                            label={sub.status === "healthy" ? `${sub.nodes_count} 节点` : "异常"}
                            tone={sub.status === "healthy" ? "ok" : "err"}
                          />
                        </View>
                        <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
                          <ActionButton label="更新" small onPress={() => refreshOne(sub)} />
                          <ActionButton label="节点" small variant="ghost" onPress={() => inspectNodes(sub)} />
                          <ActionButton label="删除" small variant="danger" onPress={() => removeOne(sub)} />
                        </View>
                      </View>

                      <Text style={{ fontSize: 12, color: pal().textSecondary, fontVariant: ["tabular-nums"] }}>
                        {sub.traffic
                          ? `已用 ${formatBytes(used)} / ${formatBytes(sub.traffic.total)}（剩余 ${formatBytes(sub.traffic.remaining)}）`
                          : "上游未返回流量信息"}
                        {sub.auto_update_hours > 0 ? ` · 每 ${sub.auto_update_hours} 小时自动更新` : ""}
                      </Text>

                      {pct !== null ? (
                        <View
                          style={{
                            height: 4,
                            borderRadius: R.pill,
                            backgroundColor: pal().bgTertiary,
                            overflow: "hidden",
                          }}
                        >
                          <View
                            style={{
                              width: `${pct}%`,
                              height: 4,
                              backgroundColor: pct > 85 ? pal().errDot : pal().accent,
                            }}
                          />
                        </View>
                      ) : null}

                      {sub.last_error ? (
                        <Text style={{ fontSize: 12, color: pal().errFg }}>
                          最近错误：{sub.last_error.summary}
                        </Text>
                      ) : null}
                    </View>
                    {idx < items().length - 1 ? (
                      <View style={{ paddingLeft: S.md }}>
                        <Hairline />
                      </View>
                    ) : null}
                  </View>
                );
              })}
            </View>
          )}
        </GroupSection>

        {previewNodes() ? (
          <GroupSection
            title={`${previewNodes()!.name} 的节点（${previewNodes()!.nodes.length}）`}
            right={
              <ActionButton
                label="关闭"
                small
                variant="ghost"
                onPress={() => previewNodes.set(null)}
              />
            }
          >
            <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
              {previewNodes()!.nodes.slice(0, 60).map((n: any) => (
                <Badge label={`${n.name ?? "node"} · ${n.type ?? "?"}`} tone="muted" />
              ))}
            </View>
          </GroupSection>
        ) : null}
      </View>
    </Scroll>
  );
}
