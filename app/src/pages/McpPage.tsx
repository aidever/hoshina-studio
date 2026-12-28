import { Clipboard, effect, Scroll, signal, Text, View } from "nsh";
import { api, apiBaseUrl, type McpIndex } from "../api";
import {
  ActionButton,
  Badge,
  CodeArea,
  CopyButton,
  DisclosureSection,
  GroupSection,
  Hairline,
  NativeSwitch,
  Notice,
  PageHeader,
  SettingRow,
} from "../components/Ui";
import { MONO_FONT, pal, S } from "../theme";

export function McpPage(props: { onBack?: () => void }) {
  const data = signal<McpIndex | null>(null);
  const createdSecret = signal<{
    label: string;
    endpoint: string;
    token: string;
    snippet: string;
  } | null>(null);
  const busy = signal(false);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);

  async function load() {
    try {
      data.set(await api.mcpIndex());
    } catch (e: any) {
      notice.set({ text: e?.message ?? "加载 MCP 状态失败", tone: "err" });
    }
  }

  effect(() => {
    load();
  });

  async function setEnabled(next: boolean) {
    busy.set(true);
    try {
      await api.mcpToggle(next);
      notice.set({
        text: next ? "已开启 AI 助手接口" : "已关闭 AI 助手接口",
        tone: "ok",
      });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "切换 MCP 开关失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  // Zero-form one-tap preset issuance: auto-enables MCP, issues token, copies config!
  async function issuePreset(kind: "readonly" | "manage") {
    busy.set(true);
    try {
      if (!data()?.enabled) {
        await api.mcpToggle(true);
      }
      const isManage = kind === "manage";
      const name = isManage ? "AI 助手（订阅管理）" : "AI 助手（只读排障）";
      const res = await api.mcpCreateConnection({
        name,
        source_scope: "all",
        publication_scope: "all",
        source_ids: [],
        publication_ids: [],
        vpn: true,
        allow_read: true,
        allow_changes: isManage,
        allow_delete: false,
        allow_restore: isManage,
        allow_probes: isManage,
        expires_in_days: 90,
      });
      const endpoint = data()?.endpoint || `${apiBaseUrl()}/mcp`;
      const token = String(res.token ?? res.secret ?? "");
      const snippet = JSON.stringify(
        {
          mcpServers: {
            "hoshina-studio": {
              url: endpoint,
              headers: token ? { Authorization: `Bearer ${token}` } : {},
            },
          },
        },
        null,
        2,
      );
      createdSecret.set({ label: name, endpoint, token, snippet });
      try {
        await Clipboard.writeText(snippet);
        notice.set({
          text: `已自动开启 MCP、签发「${name}」并复制到剪贴板，直接粘贴进 Claude / Codex 即可`,
          tone: "ok",
        });
      } catch {
        notice.set({
          text: `已签发「${name}」，点击下方按钮即可复制配置`,
          tone: "ok",
        });
      }
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "签发失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function rotate(id: string) {
    busy.set(true);
    try {
      const res = await api.mcpRotateConnection(id);
      const endpoint = data()?.endpoint || `${apiBaseUrl()}/mcp`;
      const token = String(res.token ?? res.secret ?? "");
      const snippet = JSON.stringify(
        {
          mcpServers: {
            "hoshina-studio": {
              url: endpoint,
              headers: token ? { Authorization: `Bearer ${token}` } : {},
            },
          },
        },
        null,
        2,
      );
      createdSecret.set({ label: "已轮换连接", endpoint, token, snippet });
      try {
        await Clipboard.writeText(snippet);
      } catch {}
      notice.set({ text: "新令牌已生成并复制到剪贴板，旧令牌立即失效", tone: "ok" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "轮换失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function revoke(id: string) {
    busy.set(true);
    try {
      await api.mcpRevokeConnection(id);
      notice.set({ text: "已吊销该 AI 助手凭据", tone: "info" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "吊销失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 880 }}>
        <PageHeader
          title="AI / MCP"
          subtitle="一键生成并复制配置给 Claude / Codex，无需手动填写名称或勾选权限"
          right={
            <View style={{ flexDirection: "row", gap: S.xs, alignItems: "center", flexWrap: "wrap" }}>
              {props.onBack ? (
                <ActionButton label="返回" variant="ghost" onPress={props.onBack} />
              ) : null}
              <Badge
                dot
                label={data()?.enabled ? "MCP 已启用" : "MCP 未启用"}
                tone={data()?.enabled ? "ok" : "muted"}
              />
            </View>
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        {/* One-Tap Zero-Form Presets */}
        <GroupSection
          title="一键接入 AI 助手"
          subtitle="点击即自动启用 MCP、签发凭据并复制配置片段到剪贴板"
        >
          <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
            <ActionButton
              label="一键生成并复制（只读排障）"
              variant="primary"
              disabled={busy()}
              onPress={() => issuePreset("readonly")}
            />
            <ActionButton
              label="一键生成并复制（管理订阅）"
              variant="secondary"
              disabled={busy()}
              onPress={() => issuePreset("manage")}
            />
          </View>
        </GroupSection>

        {createdSecret() ? (
          <GroupSection
            title={`${createdSecret()!.label} · 已就绪`}
            subtitle="已自动写入剪贴板，也可随时再次复制"
            right={
              <ActionButton
                label="关闭"
                small
                variant="ghost"
                onPress={() => createdSecret.set(null)}
              />
            }
          >
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <CopyButton text={createdSecret()!.snippet} label="复制 MCP JSON" />
              <CopyButton text={createdSecret()!.token} label="仅复制令牌" small />
            </View>
            <DisclosureSection title="查看配置内容">
              <CodeArea
                label="Claude / Codex MCP 配置"
                value={createdSecret()!.snippet}
                readonly
                height={140}
              />
            </DisclosureSection>
          </GroupSection>
        ) : null}

        {/* Master Switch & Endpoint */}
        <GroupSection title="服务开关" padded={false}>
          <SettingRow
            label="启用 Streamable HTTP MCP 接口"
            hint="关闭后立即拒绝所有外部 AI 工具接入"
            divider
            control={
              <NativeSwitch
                label="启用 MCP"
                checked={Boolean(data()?.enabled)}
                disabled={busy()}
                onChange={(v) => setEnabled(v)}
              />
            }
          />
          <SettingRow
            label="本机接入端点"
            hint={data()?.endpoint || `${apiBaseUrl()}/mcp`}
            control={
              <CopyButton
                text={data()?.endpoint || `${apiBaseUrl()}/mcp`}
                label="复制端点"
                small
              />
            }
          />
        </GroupSection>

        {/* Active Connections */}
        <GroupSection title={`已签发连接（${data()?.connections.length ?? 0}）`} padded={false}>
          {(data()?.connections.length ?? 0) === 0 ? (
            <View style={{ padding: S.lg }}>
              <Text style={{ fontSize: 13, color: pal().textSecondary }}>
                暂无已签发的 AI 助手连接；点击上方一键按钮即可生成。
              </Text>
            </View>
          ) : (
            <View>
              {data()!.connections.map((c, idx) => (
                <View>
                  <View
                    style={{
                      padding: S.md,
                      flexDirection: "row",
                      justifyContent: "space-between",
                      alignItems: "center",
                      flexWrap: "wrap",
                      gap: 8,
                    }}
                  >
                    <View style={{ gap: 2 }}>
                      <View style={{ flexDirection: "row", gap: 6, alignItems: "center" }}>
                        <Text style={{ fontSize: 14, fontWeight: "600", color: pal().textPrimary }}>
                          {c.name}
                        </Text>
                        <Badge
                          dot
                          label={c.revoked_at ? "已吊销" : "有效"}
                          tone={c.revoked_at ? "err" : "ok"}
                        />
                      </View>
                      <Text style={{ fontSize: 11, color: pal().textTertiary, fontFamily: MONO_FONT }}>
                        {c.scope_summary ?? "只读 / 代理状态"}
                      </Text>
                    </View>
                    {!c.revoked_at ? (
                      <View style={{ flexDirection: "row", gap: 6 }}>
                        <ActionButton label="重新生成令牌" small onPress={() => rotate(c.id)} />
                        <ActionButton label="吊销" small variant="danger" onPress={() => revoke(c.id)} />
                      </View>
                    ) : null}
                  </View>
                  {idx < data()!.connections.length - 1 ? (
                    <View style={{ paddingLeft: S.md }}>
                      <Hairline />
                    </View>
                  ) : null}
                </View>
              ))}
            </View>
          )}
        </GroupSection>
      </View>
    </Scroll>
  );
}
