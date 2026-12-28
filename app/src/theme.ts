/**
 * Hoshina Studio — Apple HIG (Liquid Glass) + Modern Semantic Design System.
 *
 * - Strictly semantic tokens adapting reactively to Light / Dark / System appearance
 * - Neutral achromatic chrome with disciplined single-accent emphasis
 * - >= 4.5:1 body contrast, tabular-nums for live telemetry, concentric corner radii
 */

import { colorScheme, setColorScheme, signal, Storage } from "nsh";

export type AppearanceMode = "system" | "light" | "dark";

const APPEARANCE_KEY = "hoshina.appearance_mode";

export const appearanceMode = signal<AppearanceMode>("system");

export function applyAppearance(mode: AppearanceMode, persist = true) {
  appearanceMode.set(mode);
  try {
    setColorScheme(mode);
  } catch {
    // non-graphical test runner fallback
  }
  if (persist) {
    Storage.setItem(APPEARANCE_KEY, mode).catch(() => {});
  }
}

export function hydrateAppearance() {
  Storage.getItem(APPEARANCE_KEY)
    .then((saved) => {
      if (saved === "light" || saved === "dark" || saved === "system") {
        applyAppearance(saved, false);
      }
    })
    .catch(() => {});
}

export interface Palette {
  isDark: boolean;
  // Layered surfaces (Apple HIG Light / Dark elevation)
  bgCanvas: string;
  bgGrouped: string;
  bgElevated: string;
  bgTertiary: string;
  bgInput: string;
  // Liquid Glass translucent chrome
  glassSidebar: string;
  glassBar: string;
  glassBorder: string;
  glassShadow: string;
  cardShadow: string;
  // Typography hierarchy
  textPrimary: string;
  textSecondary: string;
  textTertiary: string;
  // Hairlines & borders
  borderSubtle: string;
  borderStrong: string;
  // Disciplined accent (Primary CTA & active states only)
  accent: string;
  accentHover: string;
  accentSoft: string;
  accentFg: string;
  // Semantic statuses (paired with icon/dot + text, never color alone)
  okBg: string;
  okFg: string;
  okDot: string;
  warnBg: string;
  warnFg: string;
  warnDot: string;
  errBg: string;
  errFg: string;
  errDot: string;
  infoBg: string;
  infoFg: string;
  // Code / Terminal surface (always crisp high-contrast dark surface)
  codeBg: string;
  codeFg: string;
  codeBorder: string;
  // Switch track / thumb
  switchOffTrack: string;
  switchThumb: string;
}

const LIGHT: Palette = {
  isDark: false,
  bgCanvas: "#f5f5f7",
  bgGrouped: "#f5f5f7",
  bgElevated: "#ffffff",
  bgTertiary: "#ebebf0",
  bgInput: "#ffffff",
  glassSidebar: "rgba(246, 246, 249, 0.78)",
  glassBar: "rgba(255, 255, 255, 0.78)",
  glassBorder: "rgba(0, 0, 0, 0.08)",
  glassShadow: "0 8px 28px rgba(0, 0, 0, 0.06)",
  cardShadow: "0 1px 2px rgba(0, 0, 0, 0.04)",
  textPrimary: "#1d1d1f",
  textSecondary: "#636366",
  textTertiary: "#8e8e93",
  borderSubtle: "rgba(0, 0, 0, 0.08)",
  borderStrong: "rgba(0, 0, 0, 0.16)",
  accent: "#007aff",
  accentHover: "#0066d6",
  accentSoft: "rgba(0, 122, 255, 0.12)",
  accentFg: "#ffffff",
  okBg: "rgba(52, 199, 89, 0.14)",
  okFg: "#1b7a37",
  okDot: "#34c759",
  warnBg: "rgba(255, 149, 0, 0.15)",
  warnFg: "#9a5700",
  warnDot: "#ff9500",
  errBg: "rgba(255, 59, 48, 0.13)",
  errFg: "#c62820",
  errDot: "#ff3b30",
  infoBg: "rgba(0, 122, 255, 0.11)",
  infoFg: "#005ec4",
  codeBg: "#1b1c20",
  codeFg: "#f2f3f7",
  codeBorder: "rgba(255, 255, 255, 0.09)",
  switchOffTrack: "#d1d1d6",
  switchThumb: "#ffffff",
};

const DARK: Palette = {
  isDark: true,
  bgCanvas: "#141416",
  bgGrouped: "#141416",
  bgElevated: "#1e1e22",
  bgTertiary: "#2c2c32",
  bgInput: "#16161a",
  glassSidebar: "rgba(26, 26, 30, 0.78)",
  glassBar: "rgba(28, 28, 32, 0.80)",
  glassBorder: "rgba(255, 255, 255, 0.10)",
  glassShadow: "0 10px 32px rgba(0, 0, 0, 0.36)",
  cardShadow: "0 1px 2px rgba(0, 0, 0, 0.25)",
  textPrimary: "#f5f5f7",
  textSecondary: "#a1a1a8",
  textTertiary: "#6e6e76",
  borderSubtle: "rgba(255, 255, 255, 0.09)",
  borderStrong: "rgba(255, 255, 255, 0.18)",
  accent: "#0a84ff",
  accentHover: "#3399ff",
  accentSoft: "rgba(10, 132, 255, 0.20)",
  accentFg: "#ffffff",
  okBg: "rgba(48, 209, 88, 0.18)",
  okFg: "#63e284",
  okDot: "#30d158",
  warnBg: "rgba(255, 159, 10, 0.18)",
  warnFg: "#ffbe4f",
  warnDot: "#ff9f0a",
  errBg: "rgba(255, 69, 58, 0.18)",
  errFg: "#ff7b72",
  errDot: "#ff453a",
  infoBg: "rgba(10, 132, 255, 0.18)",
  infoFg: "#66b2ff",
  codeBg: "#111215",
  codeFg: "#eceef4",
  codeBorder: "rgba(255, 255, 255, 0.10)",
  switchOffTrack: "#3a3a42",
  switchThumb: "#ffffff",
};

/** Reactive Apple HIG palette synced with OS appearance & user override.
 *  Always call `pal()` inside JSX expressions (never in component setup body)
 *  so Light/Dark switching updates styles in-place without remounting state. */
export function usePalette(): Palette {
  return colorScheme() === "dark" ? DARK : LIGHT;
}

export const pal = usePalette;

/** Concentric border radii (outer = inner + padding). */
export const R = {
  xs: 6,
  sm: 8,
  md: 12,
  lg: 16,
  xl: 20,
  pill: 999,
} as const;

export const S = {
  xxs: 4,
  xs: 8,
  sm: 12,
  md: 16,
  lg: 24,
  xl: 32,
} as const;

export const MONO_FONT = "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace";

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx += 1;
  }
  return `${value.toFixed(value >= 100 ? 0 : value >= 10 ? 1 : 2)} ${units[idx]}`;
}

export function formatRate(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec < 0) return "—";
  return `${formatBytes(bytesPerSec)}/s`;
}
