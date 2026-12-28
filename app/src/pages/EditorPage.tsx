import { effect, Scroll, signal, Text, View } from "nsh";
import { api, type NodeFilter, type Profile, type Subscription } from "../api";
import {
  ActionButton,
  CodeArea,
  CopyButton,
  DisclosureSection,
  GroupSection,
  NativeSwitch,
  Notice,
  PageHeader,
  SegmentedControl,
  SettingRow,
  TextField,
  ToggleChip,
} from "../components/Ui";
import { pal, R, S } from "../theme";

const DEFAULT_SCRIPT = `function main(config) {
  return config;
}`;

const DEFAULT_FILTER_PATTERN =
  "剩余流量|套餐到期|过期时间|官网|重置|到期|Traffic|Expire|Reset|距离下次";

function slugFromName(raw: string): string {
  const ascii = raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 24);
  if (ascii) return ascii;
  return `profile-${Date.now().toString(36).slice(-5)}`;
}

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
  const filterInfoNodes = signal(
    props.initial ? Boolean(props.initial.node_filters?.[0]?.enabled) : true,
  );
  const filterMode = signal<"exclude" | "include">(
    props.initial?.node_filters?.[0]?.mode === "include" ? "include" : "exclude",
  );
  const filterPattern = signal(
    props.initial?.node_filters?.[0]?.pattern ?? DEFAULT_FILTER_PATTERN,
  );

  const sources = signal<Subscription[]>([]);
  const previewOutput = signal("");
  const previewStats = signal("");

  const busy = signal(false);
  const notice = signal<{ text: string; tone: "ok" | "err" | "info" } | null>(null);

  effect(() => {
    api
      .listSources()
      .then((list) => {
        sources.set(list);
        if (!props.initial && selectedSourceIds().length === 0 && list.length > 0) {
          selectedSourceIds.set(list.map((x) => x.id));
        }
      })
      .catch(() => {});
  });

  function toggleSource(sid: string) {
    selectedSourceIds.update((list) =>
      list.includes(sid) ? list.filter((x) => x !== sid) : [...list, sid],
    );
  }

  function buildPayload(): Profile | null {
    const trimmedName = name().trim();
    if (!trimmedName) {
      notice.set({ text: "请填写对外订阅名称（例如：家庭共用）", tone: "err" });
      return null;
    }
    const effectiveId = (id().trim() || slugFromName(trimmedName)).slice(0, 32);
    if (!id().trim()) id.set(effectiveId);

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
      filterInfoNodes() && filterPattern().trim()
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
      id: effectiveId,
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
      notice.set({ text: `对外订阅「${payload.name}」已保存`, tone: "ok" });
      if (andTest) {
        const res = await api.testProfile(payload.id, "default");
        previewOutput.set(JSON.stringify(res.output, null, 2));
        previewStats.set(
          `输出 ${res.nodes_count} 个节点${res.warnings?.length ? ` · ${res.warnings.length} 条提示` : ""}`,
        );
      }
    } catch (e: any) {
      notice.set({ text: e?.message ?? "保存失败", tone: "err" });
    } finally {
      busy.set(false);
    }
  }

  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: S.lg, gap: S.md, maxWidth: 880 }}>
        <PageHeader
          title={isEditing() ? `编辑对外订阅 · ${name() || id()}` : "新建对外订阅"}
          subtitle="勾选要合并的订阅来源即可生成独立分享链接，底层脚本与 JSON 为可选项"
          right={
            <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
              <ActionButton label="返回" variant="ghost" onPress={props.onBack} />
              <ActionButton
                label="保存并预览"
                variant="primary"
                disabled={busy()}
                onPress={() => save(true)}
              />
            </View>
          }
        />

        {notice() ? <Notice text={notice()!.text} tone={notice()!.tone} /> : null}

        <GroupSection title="名称与来源">
          <TextField
            label="显示名称"
            value={name()}
            placeholder="例如：公司办公 / 家人专用"
            onChange={(v) => name.set(v)}
          />
          <View style={{ gap: S.xs }}>
            <Text style={{ fontSize: 12, fontWeight: "600", color: pal().textSecondary }}>
              合并的订阅来源（已选 {selectedSourceIds().length} 个）
            </Text>
            {sources().length === 0 ? (
              <Text style={{ fontSize: 13, color: pal().textTertiary }}>
                尚未导入订阅，请先在「订阅」页粘贴链接导入。
              </Text>
            ) : (
              <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap" }}>
                {sources().map((s) => (
                  <ToggleChip
                    label={`${s.name} (${s.nodes_count})`}
                    checked={selectedSourceIds().includes(s.id)}
                    onToggle={() => toggleSource(s.id)}
                  />
                ))}
              </View>
            )}
          </View>
          <View style={{ backgroundColor: pal().bgCanvas, borderRadius: R.md, overflow: "hidden" }}>
            <SettingRow
              label="自动过滤流量与到期提示节点"
              hint="屏蔽「剩余流量」「套餐到期」「官网」等占位节点"
              control={
                <NativeSwitch
                  label="过滤提示节点"
                  checked={filterInfoNodes()}
                  onChange={(v) => filterInfoNodes.set(v)}
                />
              }
            />
          </View>
        </GroupSection>

        {/* Progressive disclosure: Raw ID / token / regex / JS / JSON only for code-level tweaking */}
        <DisclosureSection
          title="查看 / 编辑底层源码与自定义参数（进阶）"
          subtitle="仅在需要手写 Boa JS 脚本、自定义路径 ID 或访问令牌时展开"
        >
          <View style={{ flexDirection: "row", gap: S.sm, flexWrap: "wrap" }}>
            <TextField
              label="自定义路径 ID（留空自动生成）"
              value={id()}
              placeholder="自动生成"
              onChange={(v) => id.set(v)}
            />
            <TextField
              label="订阅访问令牌（可选）"
              value={token()}
              placeholder="留空不设密码"
              onChange={(v) => token.set(v)}
            />
          </View>
          <SegmentedControl<"reuse" | "merge" | "independent">
            compact
            items={[
              { id: "reuse", label: "复用默认底稿" },
              { id: "merge", label: "合并覆盖" },
              { id: "independent", label: "独立底稿" },
            ]}
            value={templateMode()}
            onChange={(m) => templateMode.set(m)}
          />
          {filterInfoNodes() ? (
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
                label="节点过滤正则"
                value={filterPattern()}
                onChange={(v) => filterPattern.set(v)}
              />
            </View>
          ) : null}
          <CodeArea
            label="自定义规则脚本（Boa JavaScript）"
            value={script()}
            height={170}
            onChange={(v) => script.set(v)}
          />
          <CodeArea
            label="底稿 JSON 覆盖"
            value={yamlJson()}
            height={130}
            onChange={(v) => yamlJson.set(v)}
          />
        </DisclosureSection>

        {previewOutput() ? (
          <GroupSection
            title="预览结果"
            subtitle={previewStats()}
            right={<CopyButton text={previewOutput()} label="复制输出" small />}
          >
            <CodeArea label="合成结果 JSON" value={previewOutput()} readonly height={200} />
          </GroupSection>
        ) : null}
      </View>
    </Scroll>
  );
}
