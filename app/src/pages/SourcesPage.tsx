import { effect, Scroll, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { api, apiBaseUrl, type Profile, type Settings, type Subscription } from "../api";
import {
  ActionButton,
  Badge,
  CopyButton,
  GroupSection,
  Hairline,
  Notice,
  PageHeader,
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
  const pasteText = signal("");
  const previewNodes = signal<{ name: string; nodes: any[] } | null>(null);
  const busy = signal(false);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);

  async function load() {
    try {
      const [subs, profs, s] = await Promise.all([
        api.listSources(),
        api.listProfiles().catch(() => [] as Profile[]),
        api.getSettings().catch(() => null),
      ]);
      items.set(subs);
      defaultProfile.set(profs.find((x) => x.id === "default") ?? profs[0] ?? null);
      if (s) settings.set(s);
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
            subtitle="已自动聚合全部订阅并内置国内直连、自动测速与垃圾节点过滤，可直接复制到其他设备导入"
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
              {props.onOpenEditor ? (
                <ActionButton
                  label="自定义规则"
                  variant="ghost"
                  onPress={() => props.onOpenEditor?.(defaultProfile())}
                />
              ) : null}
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

        {/* 3. Imported Subscriptions Grouped List */}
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
