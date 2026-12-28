import { Clipboard, Scroll, signal, Text, View } from "nsh";
import { Button, Collapsible, Input, Switch } from "nsh/base";
import type { JSX, ViewStyle } from "nsh";
import { MONO_FONT, pal, R, S } from "../theme";

/** Top-leading Apple HIG page header — clean whitespace, no tinted banner box. */
export function PageHeader(props: {
  title: string;
  subtitle?: string;
  right?: JSX.Element;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "flex-end",
        justifyContent: "space-between",
        gap: S.sm,
        flexWrap: "wrap",
        paddingBottom: S.xxs,
      }}
    >
      <View style={{ gap: 3, flexShrink: 1 }}>
        <Text
          style={{
            fontSize: 22,
            fontWeight: "700",
            color: pal().textPrimary,
            letterSpacing: -0.3,
          }}
        >
          {props.title}
        </Text>
        {props.subtitle ? (
          <Text style={{ fontSize: 13, color: pal().textSecondary, lineHeight: 19 }}>
            {props.subtitle}
          </Text>
        ) : null}
      </View>
      {props.right ? (
        <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "center" }}>
          {props.right}
        </View>
      ) : null}
    </View>
  );
}

/** Apple System Settings-style grouped inset surface. */
export function GroupSection(props: {
  title?: string;
  subtitle?: string;
  right?: JSX.Element;
  children?: JSX.Element;
  style?: ViewStyle;
  padded?: boolean;
}) {
  const padded = props.padded ?? true;
  return (
    <View style={{ gap: 8 }}>
      {props.title || props.right ? (
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingHorizontal: 4,
            gap: S.xs,
            flexWrap: "wrap",
          }}
        >
          <View style={{ gap: 2, flexShrink: 1 }}>
            {props.title ? (
              <Text
                style={{
                  fontSize: 13,
                  fontWeight: "600",
                  color: pal().textSecondary,
                }}
              >
                {props.title}
              </Text>
            ) : null}
            {props.subtitle ? (
              <Text style={{ fontSize: 12, color: pal().textTertiary }}>
                {props.subtitle}
              </Text>
            ) : null}
          </View>
          {props.right ? (
            <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
              {props.right}
            </View>
          ) : null}
        </View>
      ) : null}
      <View
        style={{
          backgroundColor: pal().bgElevated,
          borderWidth: 1,
          borderColor: pal().borderSubtle,
          borderRadius: R.lg,
          boxShadow: pal().cardShadow,
          padding: padded ? S.md : 0,
          gap: padded ? S.sm : 0,
          ...(props.style ?? {}),
        }}
      >
        {props.children}
      </View>
    </View>
  );
}

/** Subtle horizontal hairline divider inside grouped lists. */
export function Hairline() {
  return (
    <View
      style={{
        height: 1,
        backgroundColor: pal().borderSubtle,
      }}
    />
  );
}

/** Apple System Settings row: label + optional hint on left, control on right. */
export function SettingRow(props: {
  label: string;
  hint?: string;
  control: JSX.Element;
  divider?: boolean;
}) {
  return (
    <View>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: S.sm,
          paddingHorizontal: S.md,
          paddingVertical: 12,
          minHeight: 48,
          flexWrap: "wrap",
        }}
      >
        <View style={{ flexShrink: 1, flexGrow: 1, minWidth: 180, gap: 2 }}>
          <Text style={{ fontSize: 14, fontWeight: "500", color: pal().textPrimary }}>
            {props.label}
          </Text>
          {props.hint ? (
            <Text style={{ fontSize: 12, color: pal().textSecondary, lineHeight: 17 }}>
              {props.hint}
            </Text>
          ) : null}
        </View>
        <View style={{ alignItems: "flex-end" }}>{props.control}</View>
      </View>
      {props.divider ? (
        <View style={{ paddingLeft: S.md }}>
          <Hairline />
        </View>
      ) : null}
    </View>
  );
}

/** Accessible native Switch styled to Apple HIG proportions. */
export function NativeSwitch(props: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label?: string;
  disabled?: boolean;
}) {
  return (
    <Switch
      checked={props.checked}
      disabled={props.disabled}
      accessibilityLabel={props.label ?? "开关"}
      hitSlop={8}
      onChange={(e) => props.onChange(e.checked)}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        opacity: props.disabled ? 0.5 : 1,
      }}
      trackStyle={{
        width: 44,
        height: 26,
        borderRadius: R.pill,
        backgroundColor: props.checked ? pal().accent : pal().switchOffTrack,
        padding: 2,
        justifyContent: "center",
        alignItems: props.checked ? "flex-end" : "flex-start",
      }}
      thumbStyle={{
        width: 22,
        height: 22,
        borderRadius: R.pill,
        backgroundColor: pal().switchThumb,
        boxShadow: "0 1px 3px rgba(0, 0, 0, 0.22)",
      }}
    />
  );
}

/** Apple HIG Segmented Control (neutral track + elevated active pill). */
export function SegmentedControl<T extends string>(props: {
  items: readonly { id: T; label: string }[];
  value: T;
  onChange: (id: T) => void;
  disabled?: boolean;
  compact?: boolean;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        backgroundColor: pal().bgTertiary,
        borderRadius: R.md,
        padding: 3,
        gap: 2,
        alignSelf: "flex-start",
        flexWrap: "wrap",
        opacity: props.disabled ? 0.55 : 1,
      }}
    >
      {props.items.map((item) => {
        const active = item.id === props.value;
        return (
          <Button
            selected={active}
            disabled={props.disabled}
            onPress={() => props.onChange(item.id)}
            style={{
              backgroundColor: active ? pal().bgElevated : "transparent",
              borderRadius: R.sm,
              paddingHorizontal: props.compact ? 10 : 12,
              paddingVertical: props.compact ? 5 : 6,
              minHeight: props.compact ? 28 : 32,
              alignItems: "center",
              justifyContent: "center",
              boxShadow: active ? pal().cardShadow : "none",
            }}
          >
            <Text
              style={{
                fontSize: props.compact ? 12 : 13,
                fontWeight: active ? "600" : "500",
                color: active ? pal().textPrimary : pal().textSecondary,
              }}
            >
              {item.label}
            </Text>
          </Button>
        );
      })}
    </View>
  );
}

/** Progressive Disclosure container backed by NSH's spring-animated Collapsible. */
export function DisclosureSection(props: {
  title: string;
  subtitle?: string;
  badge?: JSX.Element;
  defaultOpen?: boolean;
  open?: boolean;
  onOpenChange?: (next: boolean) => void;
  children?: JSX.Element;
}) {
  const internalOpen = signal<boolean>(props.defaultOpen ?? false);
  const isOpen = () => (props.open !== undefined ? props.open : internalOpen());

  function toggle() {
    const next = !isOpen();
    if (props.onOpenChange) {
      props.onOpenChange(next);
    } else {
      internalOpen.set(next);
    }
  }

  return (
    <View
      style={{
        backgroundColor: pal().bgElevated,
        borderWidth: 1,
        borderColor: pal().borderSubtle,
        borderRadius: R.lg,
        boxShadow: pal().cardShadow,
        overflow: "hidden",
      }}
    >
      <Collapsible
        open={isOpen()}
        reveal
        content={
          <View
            style={{
              borderTopWidth: 1,
              borderColor: pal().borderSubtle,
              padding: S.md,
              gap: S.sm,
            }}
          >
            {props.children}
          </View>
        }
      >
        <Button
          onPress={toggle}
          accessibilityState={{ expanded: isOpen() }}
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingHorizontal: S.md,
            paddingVertical: 13,
            minHeight: 48,
            gap: S.sm,
          }}
        >
          <View style={{ flexShrink: 1, gap: 2 }}>
            <Text style={{ fontSize: 14, fontWeight: "600", color: pal().textPrimary }}>
              {props.title}
            </Text>
            {props.subtitle ? (
              <Text style={{ fontSize: 12, color: pal().textSecondary }}>
                {props.subtitle}
              </Text>
            ) : null}
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: S.xs }}>
            {props.badge ?? null}
            <Text style={{ fontSize: 12, fontWeight: "600", color: pal().textTertiary }}>
              {isOpen() ? "收起 ▾" : "展开 ▸"}
            </Text>
          </View>
        </Button>
      </Collapsible>
    </View>
  );
}

/** Semantic status pill — always pairs icon/dot + label (never color-only). */
export function Badge(props: {
  label: string;
  tone?: "ok" | "warn" | "err" | "info" | "muted";
  dot?: boolean;
}) {
  const tone = props.tone ?? "muted";
  const pick = () => {
    const p = pal();
    return {
      ok: { bg: p.okBg, fg: p.okFg, dot: p.okDot },
      warn: { bg: p.warnBg, fg: p.warnFg, dot: p.warnDot },
      err: { bg: p.errBg, fg: p.errFg, dot: p.errDot },
      info: { bg: p.infoBg, fg: p.infoFg, dot: p.accent },
      muted: { bg: p.bgTertiary, fg: p.textSecondary, dot: p.textTertiary },
    }[tone];
  };
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 6,
        backgroundColor: pick().bg,
        borderRadius: R.pill,
        paddingHorizontal: 10,
        paddingVertical: 4,
        alignSelf: "flex-start",
      }}
    >
      {props.dot ? (
        <View
          style={{
            width: 6,
            height: 6,
            borderRadius: R.pill,
            backgroundColor: pick().dot,
          }}
        />
      ) : null}
      <Text style={{ fontSize: 12, fontWeight: "600", color: pick().fg }}>
        {props.label}
      </Text>
    </View>
  );
}

/** Tabular-nums metric tile for live speed / port / connection telemetry. */
export function MetricTile(props: {
  label: string;
  value: string;
  accent?: boolean;
  sub?: string;
}) {
  return (
    <View
      style={{
        flexGrow: 1,
        minWidth: 112,
        backgroundColor: pal().bgCanvas,
        borderRadius: R.md,
        paddingHorizontal: 12,
        paddingVertical: 10,
        gap: 2,
      }}
    >
      <Text style={{ fontSize: 11, fontWeight: "500", color: pal().textSecondary }}>
        {props.label}
      </Text>
      <Text
        style={{
          fontSize: 18,
          fontWeight: "700",
          color: props.accent ? pal().accent : pal().textPrimary,
          fontVariant: ["tabular-nums"],
          letterSpacing: -0.2,
        }}
      >
        {props.value}
      </Text>
      {props.sub ? (
        <Text style={{ fontSize: 11, color: pal().textTertiary }}>{props.sub}</Text>
      ) : null}
    </View>
  );
}

export function ActionButton(props: {
  label: string;
  onPress: () => void;
  variant?: "primary" | "secondary" | "danger" | "ghost";
  disabled?: boolean;
  small?: boolean;
}) {
  const variant = props.variant ?? "secondary";
  const pick = () => {
    const p = pal();
    return {
      primary: { bg: p.accent, fg: p.accentFg, border: "transparent" },
      secondary: { bg: p.bgTertiary, fg: p.textPrimary, border: "transparent" },
      danger: { bg: p.errBg, fg: p.errFg, border: "transparent" },
      ghost: { bg: "transparent", fg: p.textSecondary, border: p.borderSubtle },
    }[variant];
  };
  return (
    <Button
      disabled={props.disabled}
      onPress={props.onPress}
      style={{
        backgroundColor: pick().bg,
        borderWidth: pick().border === "transparent" ? 0 : 1,
        borderColor: pick().border,
        borderRadius: props.small ? R.sm : R.md,
        paddingHorizontal: props.small ? 11 : 15,
        paddingVertical: props.small ? 6 : 9,
        minHeight: props.small ? 32 : 38,
        alignItems: "center",
        justifyContent: "center",
        opacity: props.disabled ? 0.48 : 1,
      }}
    >
      <Text
        style={{
          fontSize: props.small ? 12 : 13,
          fontWeight: "600",
          color: pick().fg,
        }}
      >
        {props.label}
      </Text>
    </Button>
  );
}

export function CopyButton(props: {
  text: string;
  label?: string;
  small?: boolean;
}) {
  const copied = signal(false);
  async function handleCopy() {
    if (!props.text) return;
    try {
      await Clipboard.writeText(props.text);
      copied.set(true);
      setTimeout(() => copied.set(false), 1800);
    } catch {
      copied.set(false);
    }
  }
  return (
    <ActionButton
      label={copied() ? "✓ 已复制" : (props.label ?? "复制")}
      variant={copied() ? "primary" : "secondary"}
      small={props.small}
      onPress={handleCopy}
    />
  );
}

export function TextField(props: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  masked?: boolean;
  hint?: string;
}) {
  return (
    <View style={{ gap: 5, flexGrow: 1, minWidth: 180 }}>
      <Text style={{ fontSize: 12, fontWeight: "500", color: pal().textSecondary }}>
        {props.label}
      </Text>
      <Input
        value={props.value}
        placeholder={props.placeholder ?? ""}
        masked={props.masked}
        onChange={(e) => props.onChange(e.value)}
        style={{
          backgroundColor: pal().bgInput,
          borderWidth: 1,
          borderColor: pal().borderStrong,
          borderRadius: R.sm,
          paddingHorizontal: 11,
          paddingVertical: 8,
          minHeight: 38,
          fontSize: 14,
          color: pal().textPrimary,
        }}
      />
      {props.hint ? (
        <Text style={{ fontSize: 11, color: pal().textTertiary }}>{props.hint}</Text>
      ) : null}
    </View>
  );
}

export function CodeArea(props: {
  label: string;
  value: string;
  onChange?: (v: string) => void;
  readonly?: boolean;
  height?: number;
  placeholder?: string;
}) {
  return (
    <View style={{ gap: 6 }}>
      <Text style={{ fontSize: 12, fontWeight: "500", color: pal().textSecondary }}>
        {props.label}
      </Text>
      <Input
        value={props.value}
        multiline
        readonly={props.readonly}
        placeholder={props.placeholder ?? ""}
        onChange={(e) => props.onChange?.(e.value)}
        style={{
          backgroundColor: props.readonly ? pal().codeBg : pal().bgInput,
          color: props.readonly ? pal().codeFg : pal().textPrimary,
          borderWidth: 1,
          borderColor: props.readonly ? pal().codeBorder : pal().borderStrong,
          borderRadius: R.md,
          padding: 12,
          minHeight: props.height ?? 148,
          fontSize: 12,
          fontFamily: MONO_FONT,
        }}
      />
    </View>
  );
}

export function ToggleChip(props: {
  label: string;
  checked: boolean;
  onToggle: (next: boolean) => void;
}) {
  return (
    <Button
      selected={props.checked}
      onPress={() => props.onToggle(!props.checked)}
      style={{
        backgroundColor: props.checked ? pal().accentSoft : pal().bgTertiary,
        borderWidth: 1,
        borderColor: props.checked ? pal().accent : "transparent",
        borderRadius: R.pill,
        paddingHorizontal: 12,
        paddingVertical: 6,
        minHeight: 34,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Text
        style={{
          fontSize: 12,
          fontWeight: "600",
          color: props.checked ? pal().accent : pal().textSecondary,
        }}
      >
        {props.checked ? `✓ ${props.label}` : props.label}
      </Text>
    </Button>
  );
}

export function Notice(props: { text: string; tone?: "ok" | "err" | "info" }) {
  const tone = props.tone ?? "info";
  const pick = () => {
    const p = pal();
    return {
      ok: { bg: p.okBg, fg: p.okFg, icon: "✓" },
      err: { bg: p.errBg, fg: p.errFg, icon: "!" },
      info: { bg: p.infoBg, fg: p.infoFg, icon: "i" },
    }[tone];
  };
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        backgroundColor: pick().bg,
        borderRadius: R.md,
        paddingHorizontal: 12,
        paddingVertical: 9,
      }}
    >
      <Text style={{ fontSize: 12, fontWeight: "700", color: pick().fg }}>
        {pick().icon}
      </Text>
      <Text style={{ fontSize: 13, fontWeight: "500", color: pick().fg, flexShrink: 1 }}>
        {props.text}
      </Text>
    </View>
  );
}

export function SubTabs<T extends string>(props: {
  items: { id: T; label: string }[];
  active: T;
  onSelect: (id: T) => void;
}) {
  return (
    <Scroll horizontal style={{ flexGrow: 0 }}>
      <View
        style={{
          flexDirection: "row",
          backgroundColor: pal().bgTertiary,
          borderRadius: R.md,
          padding: 3,
          gap: 2,
        }}
      >
        {props.items.map((item) => {
          const active = item.id === props.active;
          return (
            <Button
              selected={active}
              onPress={() => props.onSelect(item.id)}
              style={{
                backgroundColor: active ? pal().bgElevated : "transparent",
                borderRadius: R.sm,
                paddingHorizontal: 13,
                paddingVertical: 6,
                minHeight: 32,
                alignItems: "center",
                justifyContent: "center",
                boxShadow: active ? pal().cardShadow : "none",
              }}
            >
              <Text
                style={{
                  fontSize: 13,
                  fontWeight: active ? "600" : "500",
                  color: active ? pal().textPrimary : pal().textSecondary,
                }}
              >
                {item.label}
              </Text>
            </Button>
          );
        })}
      </View>
    </Scroll>
  );
}

export function Panel(props: {
  children?: JSX.Element;
  style?: ViewStyle;
  banner?: boolean;
}) {
  return <GroupSection style={props.style}>{props.children}</GroupSection>;
}

export function SectionTitle(props: {
  title: string;
  subtitle?: string;
  right?: JSX.Element;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: S.sm,
        flexWrap: "wrap",
      }}
    >
      <View style={{ gap: 2, flexShrink: 1 }}>
        <Text style={{ fontSize: 15, fontWeight: "600", color: pal().textPrimary }}>
          {props.title}
        </Text>
        {props.subtitle ? (
          <Text style={{ fontSize: 12, color: pal().textSecondary }}>{props.subtitle}</Text>
        ) : null}
      </View>
      {props.right ? (
        <View style={{ flexDirection: "row", gap: S.xs, flexWrap: "wrap", alignItems: "center" }}>
          {props.right}
        </View>
      ) : null}
    </View>
  );
}
