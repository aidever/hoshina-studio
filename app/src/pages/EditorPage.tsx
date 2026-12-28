import { effect, Scroll, signal, Text, View } from "nsh";
import { api, type NodeFilter, type Profile, type Subscription } from "../api";
import {
  ActionButton,
  CodeArea,
  CopyButton,
  GroupSection,
  NativeSwitch,
  Notice,
  PageHeader,
  SegmentedControl,
  SettingRow,
  TextField,
  ToggleChip,
} from "../components/Ui";
import { R, S, pal } from "../theme";

const DEFAULT_SCRIPT = `function main(config, profileName) {
  // 在此处自定义代理组与分流规则
  return config;
}`;

export function EditorPage(props: {
  initial: Profile | null;
  onBack: () => void;
}) {
  const isEditing = signal(Boolean(props.initial));
  const id = signal(props.initial?.id ?? "");
  const name = signal(props.initial?.name ?? "");
  const token = signal(props.initial?.subscription_token ?? "");
  const templateMode = signal<"independent" | "reuse" | "merge">(
    props.initial?.template_mode ?? "reuse",
  );
  const selectedSourceIds = signal<string[]>(props.initial?.subscription_ids ?? []);
  const yamlJson = signal(
    JSON.stringify(props.initial?.yaml_config ?? { mode: "rule", "mixed-port": 7890 }, null, 2),
  );
  const script = signal(props.initial?.script || DEFAULT_SCRIPT);
  const filterEnabled = signal(Boolean(props.initial?.node_filters?.[0]?.enabled));
  const filterMode = signal<"exclude" | "include">(
    props.initial?.node_filters?.[0]?.mode === "include" ? "include" : "exclude",
  );
  const filterPattern = signal(props.initial?.node_filters?.[0]?.pattern ?? "");

  const sources = signal<Subscription[]>([]);
  const testProfileName = signal("default");
  const previewOutput = signal("");
  const previewLogs = signal("");
  const previewStats = signal("");

  const busy = signal(false);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);

  effect(() => {
    api
      .listSources()
      .then((list) => sources.set(list))
      .catch(() => {});
  });

  function toggleSource(sid: string) {
    selectedSourceIds.update((list) =>
      list.includes(sid) ? list.filter((x) => x !== sid) : [...list, sid],
    );
  }

  function buildPayload(): Profile | null {
    const trimmedId = id().trim();
    const trimmedName = name().trim();
    if (!trimmedId || !trimmedName) {
      notice.set({ text: "请填写发布 ID 和显示名称", tone: "err" });
      return null;
    }
    let parsedConfig: Record<string, unknown>;
    try {
      parsedConfig = JSON.parse(yamlJson());
      if (!parsedConfig || typeof parsedConfig !== "object" || Array.isArray(parsedConfig)) {
        throw new Error("配置模板必须是 JSON 对象");
      }
    } catch (e: any) {
      notice.set({ text: `配置模板 JSON 无效：${e?.message ?? "解析错误"}`, tone: "err" });
      return null;
    }
    const filters: NodeFilter[] =
      filterEnabled() && filterPattern().trim()
        ? [
            {
              enabled: true,
              mode: filterMode(),
              pattern: filterPattern().trim(),
              ignore_case: true,
            },
          ]
        : [];
    return {
      id: trimmedId,
      name: trimmedName,
      subscription_ids: selectedSourceIds(),
      yaml_config: parsedConfig,
      template_mode: templateMode(),
      script: script(),
      node_filters: filters,
      subscription_token: token().trim() || null,
    };
  }

  async function save(andTest: boolean) {
    const payload = buildPayload();
    if (!payload) return;
    busy.set(true);
    try {
      if (isEditing()) {
        await api.updateProfile(payload.id, payload);
      } else {
        await api.createProfile(payload);
        isEditing.set(true);
      }
      notice.set({ text: `配置 ${payload.id} 已保存`, tone: "ok" });
      if (andTest) {
        const res = await api.testProfile(
          payload.id,
          testProfileName().trim() || "default",
        );
        previewOutput.set(JSON.stringify(res.output, null, 2));
        previewLogs.set(JSON.stringify(res.logs ?? [], null, 2));
        previewStats.set(
          `生成成功：${res.nodes_count} 个节点` +
            (res.warnings.length ? ` · 警告: ${res.warnings.join("; ")}` : ""),
        );
      }
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存或试算失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 1080 }}>
        <PageHeader
          title={isEditing() ? `配置编辑器：${id()}` : "新建发布配置"}
          subtitle="组合外部来源、模板策略与进程内 Boa JS 脚本，并即时试算输出"
          right={
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton label="返回列表" variant="ghost" onPress={props.onBack} />
              <ActionButton
                label="仅保存"
                variant="secondary"
                disabled={busy()}
                onPress={() => save(false)}
              />
              <ActionButton
                label="保存并试算"
                variant="primary"
                disabled={busy()}
                onPress={() => save(true)}
              />
            </View>
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        <GroupSection title="基础信息与来源组合">
          <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
            <TextField
              label="发布 ID（不可重复）"
              value={id()}
              placeholder="home-main"
              onChange={(v) => {
                if (!isEditing()) id.set(v);
              }}
            />
            <TextField
              label="发布名称"
              value={name()}
              placeholder="家用主力订阅"
              onChange={(v) => name.set(v)}
            />
            <TextField
              label="独立订阅 Token（可选）"
              value={token()}
              masked
              placeholder="留空则使用全局配置"
              onChange={(v) => token.set(v)}
            />
          </View>

          <View style={{ gap: 6 }}>
            <Text style={{ fontSize: 12, fontWeight: "500", color: pal().textSecondary }}>
              合并外部来源（可多选）
            </Text>
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              {sources().length === 0 ? (
                <Text style={{ fontSize: 12, color: pal().textTertiary }}>
                  暂无外部来源（也可空来源生成纯规则模板）
                </Text>
              ) : (
                sources().map((s) => (
                  <ToggleChip
                    label={`${s.name} (${s.nodes_count})`}
                    checked={selectedSourceIds().includes(s.id)}
                    onToggle={() => toggleSource(s.id)}
                  />
                ))
              )}
            </View>
          </View>

          <View
            style={{
              backgroundColor: pal().bgCanvas,
              borderRadius: R.md,
              overflow: "hidden",
            }}
          >
            <SettingRow
              label="模板合并模式"
              hint="决定当前配置如何继承全局基础模板"
              divider
              control={
                <SegmentedControl<"reuse" | "merge" | "independent">
                  compact
                  items={[
                    { id: "reuse", label: "复用底稿" },
                    { id: "merge", label: "底稿+叠加" },
                    { id: "independent", label: "完全独立" },
                  ]}
                  value={templateMode()}
                  onChange={(m) => templateMode.set(m)}
                />
              }
            />
            <SettingRow
              label="节点正则前置过滤"
              hint="在运行脚本前按名称过滤冗余节点（如流量/到期提示）"
              control={
                <NativeSwitch
                  label="启用节点正则过滤"
                  checked={filterEnabled()}
                  onChange={(v) => filterEnabled.set(v)}
                />
              }
            />
          </View>

          {filterEnabled() ? (
            <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap", alignItems: "flex-end" }}>
              <SegmentedControl<"exclude" | "include">
                compact
                items={[
                  { id: "exclude", label: "排除匹配" },
                  { id: "include", label: "仅保留匹配" },
                ]}
                value={filterMode()}
                onChange={(m) => filterMode.set(m)}
              />
              <TextField
                label="过滤正则表达式"
                value={filterPattern()}
                placeholder="剩余流量|过期时间|官网"
                onChange={(v) => filterPattern.set(v)}
              />
            </View>
          ) : null}
        </GroupSection>

        <GroupSection
          title="模板覆写与 JavaScript 脚本"
          subtitle="进程内 Boa JS 沙箱执行（2 秒超时 + 25 万次循环保护）"
        >
          <CodeArea
            label="模板覆写（JSON 对象）"
            value={yamlJson()}
            height={136}
            onChange={(v) => yamlJson.set(v)}
          />
          <CodeArea
            label="JavaScript 脚本（必须导出 function main(config, profileName)）"
            value={script()}
            height={186}
            onChange={(v) => script.set(v)}
          />
        </GroupSection>

        <GroupSection
          title="试算与输出预览"
          subtitle={previewStats() || "点击「保存并试算」即时验证生成的配置与控制台日志"}
          right={
            previewOutput() ? (
              <CopyButton text={previewOutput()} label="复制输出 JSON" small />
            ) : undefined
          }
        >
          <View style={{ flexDirection: "row", gap: S.sm, alignItems: "flex-end", flexWrap: "wrap" }}>
            <TextField
              label="运行时 profile 参数"
              value={testProfileName()}
              placeholder="default"
              onChange={(v) => testProfileName.set(v)}
            />
            <ActionButton
              label="运行试算"
              variant="primary"
              disabled={busy()}
              onPress={() => save(true)}
            />
          </View>
          {previewOutput() ? (
            <>
              <CodeArea label="生成结果" value={previewOutput()} readonly height={220} />
              <CodeArea label="脚本控制台日志" value={previewLogs()} readonly height={90} />
            </>
          ) : null}
        </GroupSection>
      </View>
    </Scroll>
  );
}
