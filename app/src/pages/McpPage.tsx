import { effect, Scroll, signal, Text, View } from "nsh";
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
  TextField,
  ToggleChip,
} from "../components/Ui";
import { MONO_FONT, S, pal } from "../theme";

export function McpPage(props: { onBack?: () => void }) {
  const data = signal<McpIndex | null>(null);
  const createOpen = signal<boolean>(false);
  const labelInput = signal("Claude / Codex Assistant");
  const allowRead = signal(true);
  const allowChanges = signal(false);
  const allowDelete = signal(false);
  const allowRestore = signal(false);
  const allowVpn = signal(true);
  const allowProbes = signal(false);

  const createdSecret = signal<{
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
        text: next ? "已开启 MCP 助手接口" : "已关闭 MCP 助手接口",
        tone: "ok",
      });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "切换 MCP 开关失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function createConnection() {
    const name = labelInput().trim();
    if (!name) {
      notice.set({ text: "请填写连接名称", tone: "err" });
      return;
    }
    busy.set(true);
    try {
      const res = await api.mcpCreateConnection({
        name,
        allow_read: allowRead(),
        allow_changes: allowChanges(),
        allow_delete: allowDelete(),
        allow_restore: allowRestore(),
        vpn: allowVpn(),
        allow_probes: allowProbes(),
        all_sources: true,
        all_publications: true,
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
      createdSecret.set({ endpoint, token, snippet });
      createOpen.set(false);
      notice.set({ text: "已签发 MCP 连接凭据，可直接点击原生按钮复制", tone: "ok" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "创建 MCP 连接失败", tone: "err" });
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
      createdSecret.set({
        endpoint,
        token,
        snippet: JSON.stringify(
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
        ),
      });
      notice.set({ text: "凭据已轮换，请复制新 Token", tone: "ok" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "轮换凭据失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  async function revoke(id: string) {
    busy.set(true);
    try {
      await api.mcpRevokeConnection(id);
      notice.set({ text: "已吊销 MCP 连接", tone: "info" });
      await load();
    } catch (e: any) {
      notice.set({ text: e?.message ?? "吊销失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  const endpointUrl = () => data()?.endpoint || `${apiBaseUrl()}/mcp`;

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 1040 }}>
        <PageHeader
          title="AI / MCP"
          subtitle="Streamable HTTP MCP 服务端，所有复制操作均直连跨平台原生剪贴板"
          right={
            <View style={{ flexDirection: "row", gap: S.xs, alignItems: "center" }}>
              {props.onBack ? (
                <ActionButton label="返回" variant="ghost" onPress={props.onBack} />
              ) : null}
              <Badge
                dot
                label={data()?.enabled ? "MCP 已启用" : "MCP 未启用"}
                tone={data()?.enabled ? "ok" : "muted"}
              />
              <ActionButton
                label="+ 签发新凭据"
                variant="primary"
                onPress={() => createOpen.set(!createOpen())}
              />
            </View>
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        {/* Service Toggle & Endpoint */}
        <GroupSection title="MCP 服务状态" padded={false}>
          <SettingRow
            label="启用 Streamable HTTP MCP 接口"
            hint="允许授权的 AI 助手（Claude / Codex / Antigravity）按细粒度权限读写配置与查询代理状态"
            divider
            control={
              <NativeSwitch
                label="启用 MCP 接口"
                checked={data()?.enabled ?? false}
                disabled={busy() || !data()}
                onChange={(v) => setEnabled(v)}
              />
            }
          />
          <SettingRow
            label="服务接入端点"
            hint={endpointUrl()}
            control={<CopyButton text={endpointUrl()} label="复制端点 URL" small />}
          />
        </GroupSection>

        {/* One-time Secret Display with Native Copy */}
        {createdSecret() ? (
          <GroupSection
            title="一次性凭据（仅本次展示）"
            subtitle="使用系统原生剪贴板直接复制，不受浏览器 HTTP/HTTPS 或安全上下文限制"
            right={
              <View style={{ flexDirection: "row", gap: S.xs }}>
                <CopyButton text={createdSecret()!.token} label="复制 Token" small />
                <CopyButton text={createdSecret()!.snippet} label="复制 MCP JSON" small />
                <ActionButton
                  label="隐藏"
                  variant="ghost"
                  small
                  onPress={() => createdSecret.set(null)}
                />
              </View>
            }
          >
            <CodeArea
              label="MCP 客户端配置片段"
              value={createdSecret()!.snippet}
              readonly
              height={150}
            />
          </GroupSection>
        ) : null}

        {/* Progressive Disclosure: Create Connection */}
        <DisclosureSection
          title="签发新的 AI 助手连接凭据"
          subtitle="自定义只读、VPN 查询、配置变更、版本恢复等细粒度权限"
          open={createOpen()}
          onOpenChange={(v) => createOpen.set(v)}
        >
          <TextField
            label="连接名称"
            value={labelInput()}
            onChange={(v) => labelInput.set(v)}
          />
          <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
            <ToggleChip label="读取配置与状态" checked={allowRead()} onToggle={(v) => allowRead.set(v)} />
            <ToggleChip label="访问 VPN/P2P 状态" checked={allowVpn()} onToggle={(v) => allowVpn.set(v)} />
            <ToggleChip label="允许变更申请" checked={allowChanges()} onToggle={(v) => allowChanges.set(v)} />
            <ToggleChip label="允许版本恢复" checked={allowRestore()} onToggle={(v) => allowRestore.set(v)} />
            <ToggleChip label="允许删除对象" checked={allowDelete()} onToggle={(v) => allowDelete.set(v)} />
            <ToggleChip label="允许主动探测" checked={allowProbes()} onToggle={(v) => allowProbes.set(v)} />
          </View>
          <View style={{ flexDirection: "row", gap: S.xs }}>
            <ActionButton
              label="生成连接凭据"
              variant="primary"
              disabled={busy()}
              onPress={createConnection}
            />
            <ActionButton label="取消" variant="ghost" onPress={() => createOpen.set(false)} />
          </View>
        </DisclosureSection>

        {/* Issued Connections List */}
        <GroupSection title={`已签发连接（${data()?.connections?.length ?? 0}）`} padded={false}>
          {(data()?.connections?.length ?? 0) === 0 ? (
            <View style={{ padding: S.md }}>
              <Text style={{ fontSize: 13, color: pal().textSecondary }}>
                暂无已签发的 MCP 连接。
              </Text>
            </View>
          ) : (
            <View>
              {(data()?.connections ?? []).map((conn: any, idx: number) => (
                <View>
                  <View
                    style={{
                      flexDirection: "row",
                      justifyContent: "space-between",
                      alignItems: "center",
                      padding: S.md,
                      flexWrap: "wrap",
                      gap: 8,
                    }}
                  >
                    <View style={{ gap: 2 }}>
                      <Text style={{ fontSize: 14, fontWeight: "600", color: pal().textPrimary }}>
                        {conn.name}
                      </Text>
                      <Text
                        style={{
                          fontSize: 11,
                          color: pal().textSecondary,
                          fontFamily: MONO_FONT,
                        }}
                      >
                        {conn.id} · {conn.status ?? "active"}
                      </Text>
                    </View>
                    <View style={{ flexDirection: "row", gap: 6 }}>
                      <ActionButton label="轮换密钥" small onPress={() => rotate(conn.id)} />
                      <ActionButton label="吊销" small variant="danger" onPress={() => revoke(conn.id)} />
                    </View>
                  </View>
                  {idx < (data()?.connections?.length ?? 0) - 1 ? (
                    <View style={{ paddingLeft: S.md }}>
                      <Hairline />
                    </View>
                  ) : null}
                </View>
              ))}
            </View>
          )}
        </GroupSection>

        {/* Collapsible Audit Log */}
        {(data()?.audit?.length ?? 0) > 0 ? (
          <DisclosureSection
            title={`MCP 审计日志（最近 ${data()!.audit!.length} 条）`}
            subtitle="查看 AI 助手最近的调用与审批轨迹"
          >
            <CodeArea
              label="审计记录 JSON"
              readonly
              height={160}
              value={JSON.stringify(data()!.audit!.slice(0, 20), null, 2)}
            />
          </DisclosureSection>
        ) : null}
      </View>
    </Scroll>
  );
}
