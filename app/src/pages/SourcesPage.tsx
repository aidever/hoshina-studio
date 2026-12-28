import { effect, Scroll, signal, Text, View } from "nsh";
import { api, type Subscription } from "../api";
import {
  ActionButton,
  Badge,
  DisclosureSection,
  GroupSection,
  Hairline,
  NativeSwitch,
  Notice,
  PageHeader,
  SegmentedControl,
  SettingRow,
  TextField,
} from "../components/Ui";
import { formatBytes, R, S, pal } from "../theme";

const INTERVAL_ITEMS = [
  { id: "0", label: "手动" },
  { id: "1", label: "1h" },
  { id: "6", label: "6h" },
  { id: "12", label: "12h" },
  { id: "24", label: "24h" },
] as const;

export function SourcesPage() {
  const items = signal<Subscription[]>([]);
  const formOpen = signal<boolean>(false);
  const editingId = signal<string | null>(null);
  const idInput = signal("");
  const nameInput = signal("");
  const urlInput = signal("");
  const autoHours = signal(0);
  const keepGroups = signal(false);

  const previewNodes = signal<{ id: string; nodes: any[] } | null>(null);
  const busy = signal(false);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);

  async function load() {
    try {
      items.set(await api.listSources());
    } catch (e: any) {
      notice.set({ text: e?.message ?? "加载外部来源失败", tone: "err" });
    }
  }

  effect(() => {
    load();
  });

  function resetForm() {
    editingId.set(null);
    idInput.set("");
    nameInput.set("");
    urlInput.set("");
    autoHours.set(0);
    keepGroups.set(false);
    formOpen.set(false);
  }

  function startEdit(sub: Subscription) {
    editingId.set(sub.id);
    idInput.set(sub.id);
    nameInput.set(sub.display_name_override ?? sub.name);
    urlInput.set(sub.url);
    autoHours.set(sub.auto_update_hours ?? 0);
    keepGroups.set(sub.keep_proxy_groups ?? false);
    formOpen.set(true);
  }

  async function submit() {
    const id = idInput().trim();
    const url = urlInput().trim();
    if (!id || !url) {
      notice.set({ text: "请填写短 ID 和订阅 URL", tone: "err" });
      return;
    }
    busy.set(true);
    try {
      if (editingId()) {
        await api.updateSource(editingId()!, {
          url,
          name: nameInput().trim() || undefined,
          auto_update_hours: autoHours(),
          keep_proxy_groups: keepGroups(),
        });
        notice.set({ text: `已更新外部来源 ${id}`, tone: "ok" });
      } else {
        await api.createSource({
          id,
          url,
          name: nameInput().trim() || undefined,
          auto_update_hours: autoHours(),
          keep_proxy_groups: keepGroups(),
        });
        notice.set({ text: `已添加外部来源 ${id}`, tone: "ok" });
      }
      resetForm();
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存外部来源失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function refreshAll() {
    busy.set(true);
    try {
      await api.refreshAllSources();
      notice.set({ text: "全部外部来源已刷新", tone: "ok" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "刷新全部来源失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function refreshOne(id: string) {
    busy.set(true);
    try {
      await api.refreshSource(id);
      notice.set({ text: `来源 ${id} 刷新成功`, tone: "ok" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "刷新失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function inspectNodes(id: string) {
    try {
      const nodes = await api.sourceNodes(id);
      previewNodes.set({ id, nodes });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "读取节点失败", tone: "err" });
    }
  }

  async function removeOne(id: string) {
    busy.set(true);
    try {
      await api.deleteSource(id);
      notice.set({ text: `已删除来源 ${id}`, tone: "info" });
      if (previewNodes()?.id === id) previewNodes.set(null);
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "删除来源失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 1040 }}>
        <PageHeader
          title="外部来源"
          subtitle="管理外部机场订阅链接、定时刷新周期与本地节点缓存"
          right={
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton
                label="全部刷新"
                variant="secondary"
                disabled={busy() || items().length === 0}
                onPress={refreshAll}
              />
              <ActionButton
                label={formOpen() && !editingId() ? "收起表单" : "+ 添加订阅源"}
                variant="primary"
                onPress={() => {
                  if (editingId()) {
                    resetForm();
                    formOpen.set(true);
                  } else {
                    formOpen.set(!formOpen());
                  }
                }}
              />
            </View>
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        {/* Progressive Disclosure Form */}
        <DisclosureSection
          title={editingId() ? `编辑外部来源：${editingId()}` : "添加新的外部订阅源"}
          subtitle="支持 Clash YAML、Base64 与通用节点订阅链接"
          open={formOpen()}
          onOpenChange={(v) => {
            formOpen.set(v);
            if (!v && editingId()) resetForm();
          }}
        >
          <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
            <TextField
              label="短 ID（1–32 字母数字/-/_）"
              value={idInput()}
              placeholder="airport-a"
              onChange={(v) => {
                if (!editingId()) idInput.set(v);
              }}
            />
            <TextField
              label="显示名称（留空自动识别）"
              value={nameInput()}
              placeholder="主力机场"
              onChange={(v) => nameInput.set(v)}
            />
          </View>

          <TextField
            label="订阅 URL"
            value={urlInput()}
            placeholder="https://example.com/sub?token=..."
            onChange={(v) => urlInput.set(v)}
          />

          <View
            style={{
              backgroundColor: pal().bgCanvas,
              borderRadius: R.md,
              overflow: "hidden",
            }}
          >
            <SettingRow
              label="自动刷新周期"
              hint="后台定时同步最新节点与剩余流量"
              divider
              control={
                <SegmentedControl<string>
                  compact
                  items={INTERVAL_ITEMS}
                  value={String(autoHours())}
                  onChange={(v) => autoHours.set(Number(v) || 0)}
                />
              }
            />
            <SettingRow
              label="保留上游策略组"
              hint="合并订阅时保留机场自带的 proxy-groups 结构"
              control={
                <NativeSwitch
                  label="保留上游策略组"
                  checked={keepGroups()}
                  onChange={(v) => keepGroups.set(v)}
                />
              }
            />
          </View>

          <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
            <ActionButton
              label={editingId() ? "保存修改" : "保存并拉取"}
              variant="primary"
              disabled={busy()}
              onPress={submit}
            />
            <ActionButton label="取消" variant="ghost" onPress={resetForm} />
          </View>
        </DisclosureSection>

        {/* Content-First: Saved Sources Grouped List */}
        <GroupSection title={`已保存来源（${items().length}）`} padded={false}>
          {items().length === 0 ? (
            <View style={{ padding: S.lg, gap: 6 }}>
              <Text style={{ fontSize: 14, fontWeight: "600", color: pal().textPrimary }}>
                还没有外部订阅源
              </Text>
              <Text style={{ fontSize: 13, color: pal().textSecondary }}>
                点击右上角「+ 添加订阅源」导入你的机场订阅链接，系统会自动解析节点并缓存。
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
                          <Badge label={sub.id} tone="muted" />
                          <Badge
                            dot
                            label={sub.status === "healthy" ? "正常" : sub.status}
                            tone={sub.status === "healthy" ? "ok" : "err"}
                          />
                          <Badge label={`${sub.nodes_count} 节点`} tone="info" />
                        </View>
                        <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
                          <ActionButton label="刷新" small onPress={() => refreshOne(sub.id)} />
                          <ActionButton label="节点" small variant="ghost" onPress={() => inspectNodes(sub.id)} />
                          <ActionButton label="编辑" small variant="ghost" onPress={() => startEdit(sub)} />
                          <ActionButton label="删除" small variant="danger" onPress={() => removeOne(sub.id)} />
                        </View>
                      </View>

                      <Text
                        style={{
                          fontSize: 12,
                          color: pal().textSecondary,
                          fontVariant: ["tabular-nums"],
                        }}
                      >
                        {sub.traffic
                          ? `流量：已用 ${formatBytes(used)} / ${formatBytes(sub.traffic.total)}（剩余 ${formatBytes(sub.traffic.remaining)}）`
                          : "流量：上游未提供"}
                        {` · 更新：${sub.auto_update_hours > 0 ? `每 ${sub.auto_update_hours} 小时` : "手动"}`}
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

        {/* Node Preview Panel */}
        {previewNodes() ? (
          <GroupSection
            title={`节点预览：${previewNodes()!.id}（共 ${previewNodes()!.nodes.length} 个）`}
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
