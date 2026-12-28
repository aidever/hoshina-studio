import { effect, Scroll, signal, Text, View } from "nsh";
import { api, apiBaseUrl, type Profile, type Settings } from "../api";
import {
  ActionButton,
  Badge,
  CopyButton,
  GroupSection,
  Hairline,
  Notice,
  PageHeader,
} from "../components/Ui";
import { MONO_FONT, R, S, pal } from "../theme";

export function PublicationsPage(props: {
  onOpenEditor: (profile: Profile | null) => void;
  onBack?: () => void;
}) {
  const profiles = signal<Profile[]>([]);
  const settings = signal<Settings | null>(null);
  const historyFor = signal<{
    id: string;
    items: { revision: number; saved_at: string; name: string }[];
  } | null>(null);
  const busy = signal(false);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);

  async function load() {
    try {
      const [pr, s] = await Promise.all([api.listProfiles(), api.getSettings()]);
      profiles.set(pr);
      settings.set(s);
    } catch (e: any) {
      notice.set({ text: e?.message ?? "加载订阅发布失败", tone: "err" });
    }
  }

  effect(() => {
    load();
  });

  function buildSubUrl(prof: Profile): string {
    const base = settings()?.base_url?.trim() || apiBaseUrl();
    const tokenPart = prof.subscription_token
      ? `?token=${encodeURIComponent(prof.subscription_token)}`
      : "";
    return `${base}/sub/${encodeURIComponent(prof.id)}${tokenPart}`;
  }

  async function openHistory(id: string) {
    try {
      const items = await api.profileHistory(id);
      historyFor.set({ id, items });
    } catch (e: any) {
      notice.set({ text: e?.message ?? "读取历史版本失败", tone: "err" });
    }
  }

  async function restore(id: string, rev: number) {
    busy.set(true);
    try {
      await api.restoreProfile(id, rev);
      notice.set({ text: `已恢复 ${id} 到版本 #${rev}`, tone: "ok" });
      await load();
      await openHistory(id);
    } catch (e: any) {
      notice.set({ text: e?.message ?? "恢复版本失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function remove(id: string) {
    busy.set(true);
    try {
      await api.deleteProfile(id);
      notice.set({ text: `已删除订阅发布 ${id}`, tone: "info" });
      if (historyFor()?.id === id) historyFor.set(null);
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "删除订阅失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 1040 }}>
        <PageHeader
          title="订阅发布"
          subtitle="聚合外部来源、套用共享底稿与 Boa JavaScript 规则脚本，生成可订阅的 Clash YAML"
          right={
            <View style={{ flexDirection: "row", gap: S.xs }}>
              {props.onBack ? (
                <ActionButton label="返回" variant="ghost" onPress={props.onBack} />
              ) : null}
              <ActionButton
                label="+ 新建发布配置"
                variant="primary"
                onPress={() => props.onOpenEditor(null)}
              />
            </View>
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        <GroupSection title={`发布列表（${profiles().length}）`} padded={false}>
          {profiles().length === 0 ? (
            <View style={{ padding: S.lg, gap: 6 }}>
              <Text style={{ fontSize: 14, fontWeight: "600", color: pal().textPrimary }}>
                还没有发布配置
              </Text>
              <Text style={{ fontSize: 13, color: pal().textSecondary }}>
                点击右上角「+ 新建发布配置」进入编辑器，将外部来源合成为自己的专属订阅。
              </Text>
            </View>
          ) : (
            <View>
              {profiles().map((prof, idx) => {
                const subUrl = buildSubUrl(prof);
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
                            {prof.name}
                          </Text>
                          <Badge label={prof.id} tone="muted" />
                          <Badge label={`模板 ${prof.template_mode}`} tone="info" />
                          <Badge dot label={`${prof.subscription_ids.length} 个来源`} tone="ok" />
                        </View>
                        <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
                          <CopyButton text={subUrl} label="复制链接" small />
                          <ActionButton
                            label="编辑 / 试算"
                            variant="primary"
                            small
                            onPress={() => props.onOpenEditor(prof)}
                          />
                          <ActionButton
                            label="版本历史"
                            variant="ghost"
                            small
                            onPress={() => openHistory(prof.id)}
                          />
                          <ActionButton
                            label="删除"
                            variant="danger"
                            small
                            disabled={busy()}
                            onPress={() => remove(prof.id)}
                          />
                        </View>
                      </View>
                      <Text
                        style={{
                          fontSize: 12,
                          color: pal().textSecondary,
                          fontFamily: MONO_FONT,
                        }}
                      >
                        {subUrl}
                      </Text>
                    </View>
                    {idx < profiles().length - 1 ? (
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

        {historyFor() ? (
          <GroupSection
            title={`历史版本：${historyFor()!.id}`}
            right={
              <ActionButton
                label="关闭"
                small
                variant="ghost"
                onPress={() => historyFor.set(null)}
              />
            }
          >
            {historyFor()!.items.length === 0 ? (
              <Text style={{ fontSize: 13, color: pal().textSecondary }}>暂无历史记录</Text>
            ) : (
              <View style={{ gap: S.xs }}>
                {historyFor()!.items.map((h) => (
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
                    <Text style={{ fontSize: 13, color: pal().textPrimary }}>
                      #{h.revision} · {h.name} · {h.saved_at}
                    </Text>
                    <ActionButton
                      label="恢复此版本"
                      small
                      variant="secondary"
                      disabled={busy()}
                      onPress={() => restore(historyFor()!.id, h.revision)}
                    />
                  </View>
                ))}
              </View>
            )}
          </GroupSection>
        ) : null}
      </View>
    </Scroll>
  );
}
