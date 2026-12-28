import { effect, Image, mount, platform, signal, Storage, Text, View } from "nsh";
import { Button } from "nsh/base";
import {
  Application,
  titleBar,
  Tray,
  Window,
  type WindowRef,
} from "nsh/desktop";
import { BackHandler, Haptics } from "nsh/mobile";
import { CoreRuntime } from "hoshina-native";
import hoshinaAvatar from "./assets/hoshina.png";
import { api, apiBaseUrl, setApiBaseUrl, type Profile } from "./src/api";
import { EditorPage } from "./src/pages/EditorPage";
import { McpPage } from "./src/pages/McpPage";
import { PublicationsPage } from "./src/pages/PublicationsPage";
import { SettingsPage } from "./src/pages/SettingsPage";
import { SourcesPage } from "./src/pages/SourcesPage";
import { VpnPage } from "./src/pages/VpnPage";
import {
  appearanceMode,
  applyAppearance,
  hydrateAppearance,
  pal,
  R,
  S,
  type AppearanceMode,
} from "./src/theme";

export type RouteId = "vpn" | "sources" | "settings" | "publications" | "editor" | "mcp";

const PRIMARY_NAV: { id: RouteId; icon: string; label: string }[] = [
  { id: "vpn", icon: "◎", label: "代理" },
  { id: "sources", icon: "✦", label: "订阅" },
  { id: "settings", icon: "⚙", label: "设置" },
];

const ADVANCED_NAV: { id: RouteId; icon: string; label: string }[] = [
  { id: "publications", icon: "✎", label: "规则与脚本" },
  { id: "mcp", icon: "⌘", label: "AI / MCP" },
];

const REMOTE_URL_KEY = "hoshina.remote_api_url";

// Boot embedded pure-Rust core once at startup before mounting the reactive graph
let INITIAL_EMBEDDED_URL = "";
let INITIAL_BOOT_ERROR = "";
try {
  INITIAL_EMBEDDED_URL = CoreRuntime.ensureStarted(null);
  if (INITIAL_EMBEDDED_URL) {
    setApiBaseUrl(INITIAL_EMBEDDED_URL);
  } else {
    INITIAL_BOOT_ERROR =
      CoreRuntime.lastError() ||
      "内嵌 Rust 核心启动失败，请在设置中检查数据目录或连接远端 hoshina-daemon。";
  }
} catch (e: any) {
  INITIAL_BOOT_ERROR = `内嵌 Rust 核心初始化异常：${e?.message ?? String(e)}`;
}

const closeToTrayEnabled = signal<boolean>(true);
let mainWindowRef: WindowRef | null = null;

function showMainWindow() {
  try {
    const win = mainWindowRef ?? Window.get("main");
    if (win) {
      win.show();
      win.focus();
    }
  } catch {
    // non-desktop or headless test environment
  }
}

function cycleAppearance() {
  const order: AppearanceMode[] = ["system", "light", "dark"];
  const idx = order.indexOf(appearanceMode());
  applyAppearance(order[(idx + 1) % order.length]);
}

function appearanceLabel(mode: AppearanceMode): string {
  if (mode === "light") return "☀ 浅色";
  if (mode === "dark") return "☾ 深色";
  return "◐ 自动";
}

function App() {
  const route = signal<RouteId>("vpn");
  const sidebarCollapsed = signal<boolean>(false);
  const editingProfile = signal<Profile | null>(null);
  const embeddedUrl = signal<string>(INITIAL_EMBEDDED_URL);
  const bootError = signal<string>(INITIAL_BOOT_ERROR);
  const trayRunning = signal<boolean>(false);
  const traySysProxy = signal<boolean>(false);
  const trayMode = signal<string>("rule");

  const isMobile = platform.os === "android" || platform.os === "ios";

  // Hydrate persisted appearance, remote URL, and close-to-tray preference
  effect(() => {
    hydrateAppearance();
    Storage.getItem(REMOTE_URL_KEY)
      .then((saved) => {
        if (saved && saved.trim()) {
          setApiBaseUrl(saved.trim());
        }
      })
      .catch(() => {});
    api
      .platformConfig()
      .then((cfg) => {
        closeToTrayEnabled.set(cfg.close_to_tray);
      })
      .catch(() => {});
  });

  // Android / Mobile native BackHandler adaptation
  if (isMobile) {
    effect(() => {
      try {
        return BackHandler.on("press", () => {
          if (route() === "editor") {
            editingProfile.set(null);
            route.set("publications");
            return true;
          }
          if (route() === "publications" || route() === "mcp") {
            route.set("settings");
            return true;
          }
          if (route() !== "vpn") {
            route.set("vpn");
            return true;
          }
          return false;
        });
      } catch {
        return undefined;
      }
    });
  }

  // Desktop System Tray + Close-to-Tray + Single-Instance reopen + Clean Quit
  if (!isMobile) {
    effect(() => {
      try {
        Application.setQuitMode(closeToTrayEnabled() ? "explicit" : "platform");
      } catch {}
    });

    effect(() => {
      const cleanups: (() => void)[] = [];
      try {
        cleanups.push(Application.on("reopen", () => showMainWindow()));
        cleanups.push(Application.on("secondInstance", () => showMainWindow()));
        cleanups.push(
          Application.on("quit", async () => {
            try {
              await api.setSysProxy({ enabled: false });
            } catch {}
          }),
        );
      } catch {}

      const syncTrayState = async () => {
        try {
          const [snap, pstat] = await Promise.all([
            api.vpnStatus(),
            api.platformStatus(),
          ]);
          trayRunning.set(snap.state === "running");
          traySysProxy.set(pstat.system_proxy_active);
          trayMode.set(snap.mode || "rule");
          closeToTrayEnabled.set(
            (await api.platformConfig().catch(() => null))?.close_to_tray ??
              closeToTrayEnabled(),
          );
        } catch {}
      };

      syncTrayState();
      const timer = setInterval(syncTrayState, 5000);
      return () => {
        clearInterval(timer);
        for (const off of cleanups) {
          try {
            off();
          } catch {}
        }
      };
    });

    effect(() => {
      const running = trayRunning();
      const sysProxyOn = traySysProxy();
      const mode = trayMode();
      try {
        Tray.set({
          icon: hoshinaAvatar,
          tooltip: running
            ? `Hoshina Studio · 已连接 (${mode.toUpperCase()}${sysProxyOn ? " · 系统代理" : ""})`
            : "Hoshina Studio · 星奈小筑",
          menu: [
            { label: "显示主窗口", onSelect: () => showMainWindow() },
            { type: "separator" },
            {
              label: sysProxyOn ? "关闭系统代理" : "开启系统代理",
              checked: sysProxyOn,
              onSelect: () => {
                api
                  .setSysProxy({ enabled: !sysProxyOn })
                  .then((r) => traySysProxy.set(r.active))
                  .catch(() => {});
              },
            },
            {
              label: "代理模式",
              submenu: [
                {
                  label: "规则模式",
                  checked: mode === "rule",
                  disabled: !running,
                  onSelect: () => {
                    api.vpnSetMode("rule").then((s) => trayMode.set(s.mode)).catch(() => {});
                  },
                },
                {
                  label: "全局模式",
                  checked: mode === "global",
                  disabled: !running,
                  onSelect: () => {
                    api.vpnSetMode("global").then((s) => trayMode.set(s.mode)).catch(() => {});
                  },
                },
                {
                  label: "直连模式",
                  checked: mode === "direct",
                  disabled: !running,
                  onSelect: () => {
                    api.vpnSetMode("direct").then((s) => trayMode.set(s.mode)).catch(() => {});
                  },
                },
              ],
            },
            { type: "separator" },
            {
              label: running ? "断开代理" : "连接代理",
              onSelect: () => {
                if (running) {
                  api.vpnStop().then(() => {
                    trayRunning.set(false);
                    traySysProxy.set(false);
                  }).catch(() => {});
                } else {
                  api
                    .vpnStart({ kind: "profile", id: "default", tun: false })
                    .catch(() => api.vpnStart({ kind: "direct", id: "direct", tun: false }))
                    .then(() => trayRunning.set(true))
                    .catch(() => {});
                }
              },
            },
            { type: "separator" },
            {
              label: "退出 Hoshina Studio",
              onSelect: () => {
                api
                  .setSysProxy({ enabled: false })
                  .catch(() => {})
                  .finally(() => {
                    try {
                      Application.quit();
                    } catch {}
                  });
              },
            },
          ],
          onClick: () => showMainWindow(),
        });
      } catch {}
    });
  }

  function openEditor(profile: Profile | null) {
    editingProfile.set(profile);
    route.set("editor");
  }

  function selectMobileTab(id: RouteId) {
    try {
      Haptics.selection();
    } catch {}
    route.set(id);
  }

  function renderPage() {
    if (!apiBaseUrl() && bootError()) {
      return (
        <View style={{ flex: 1, alignItems: "center", justifyContent: "center", padding: S.lg }}>
          <Text style={{ fontSize: 15, color: pal().errFg }}>{bootError()}</Text>
        </View>
      );
    }
    switch (route()) {
      case "vpn":
        return <VpnPage onGoSubscriptions={() => route.set("sources")} />;
      case "sources":
        return (
          <SourcesPage
            onOpenEditor={openEditor}
            onOpenPublications={() => route.set("publications")}
            onGoVpn={() => route.set("vpn")}
          />
        );
      case "publications":
        return (
          <PublicationsPage
            onOpenEditor={openEditor}
            onBack={() => route.set("sources")}
          />
        );
      case "editor":
        return (
          <EditorPage
            initial={editingProfile()}
            onBack={() => {
              editingProfile.set(null);
              route.set("sources");
            }}
          />
        );
      case "mcp":
        return <McpPage onBack={() => route.set("settings")} />;
      case "settings":
        return (
          <SettingsPage
            embeddedUrl={embeddedUrl()}
            onOpenAdvanced={(target) => route.set(target)}
          />
        );
    }
  }

  // Mobile layout (Android / iOS): Clean 3-tab Apple HIG Liquid Glass chrome
  if (isMobile) {
    return (
      <View
        style={{
          flex: 1,
          backgroundColor: pal().bgCanvas,
          paddingTop: "env(safe-area-inset-top)",
          paddingBottom: "env(safe-area-inset-bottom)",
        }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingHorizontal: S.md,
            paddingVertical: 10,
            backgroundColor: pal().glassBar,
            backdropFilter: "blur(20px) saturate(180%)",
            borderBottomWidth: 1,
            borderColor: pal().glassBorder,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
            <Image
              src={hoshinaAvatar}
              style={{ width: 28, height: 28, borderRadius: R.sm }}
            />
            <Text style={{ fontSize: 17, fontWeight: "700", color: pal().textPrimary }}>
              星奈小筑
            </Text>
          </View>
          <Button
            onPress={cycleAppearance}
            style={{
              backgroundColor: pal().bgTertiary,
              borderRadius: R.pill,
              paddingHorizontal: 11,
              paddingVertical: 6,
              minHeight: 32,
              justifyContent: "center",
            }}
          >
            <Text style={{ fontSize: 11, fontWeight: "600", color: pal().textSecondary }}>
              {appearanceLabel(appearanceMode())}
            </Text>
          </Button>
        </View>

        <View style={{ flex: 1 }}>{renderPage()}</View>

        <View
          style={{
            flexDirection: "row",
            backgroundColor: pal().glassBar,
            backdropFilter: "blur(20px) saturate(180%)",
            borderTopWidth: 1,
            borderColor: pal().glassBorder,
            paddingHorizontal: 12,
            paddingVertical: 6,
            gap: 8,
          }}
        >
          {PRIMARY_NAV.map((item) => {
            const active =
              route() === item.id ||
              (item.id === "sources" && (route() === "publications" || route() === "editor")) ||
              (item.id === "settings" && route() === "mcp");
            return (
              <Button
                selected={active}
                onPress={() => selectMobileTab(item.id)}
                style={{
                  flex: 1,
                  minHeight: 48,
                  borderRadius: R.md,
                  backgroundColor: active ? pal().accentSoft : "transparent",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 2,
                  paddingVertical: 5,
                }}
              >
                <Text style={{ fontSize: 15, color: active ? pal().accent : pal().textSecondary }}>
                  {item.icon}
                </Text>
                <Text
                  style={{
                    fontSize: 11,
                    fontWeight: active ? "600" : "500",
                    color: active ? pal().accent : pal().textSecondary,
                  }}
                >
                  {item.label}
                </Text>
              </Button>
            );
          })}
        </View>
      </View>
    );
  }

  // Desktop layout: Apple HIG Liquid Glass sidebar (3 primary tabs + quiet advanced tools)
  const tb = (() => {
    try {
      return titleBar();
    } catch {
      return { height: 0, left: 0, right: 0 };
    }
  })();
  const topInset = tb.height > 0 ? Math.max(tb.height, 40) : 14;

  return (
    <View
      style={{
        flex: 1,
        flexDirection: "row",
        backgroundColor: pal().bgCanvas,
      }}
    >
      <View
        macos={{ backdrop: { material: "sidebar", blending: "behindWindow" } }}
        style={{
          width: sidebarCollapsed() ? 68 : 216,
          backgroundColor: pal().glassSidebar,
          backdropFilter: "blur(24px) saturate(180%)",
          borderRightWidth: 1,
          borderColor: pal().glassBorder,
          paddingTop: topInset,
          paddingHorizontal: sidebarCollapsed() ? 10 : 12,
          paddingBottom: 12,
          justifyContent: "space-between",
          gap: S.md,
        }}
      >
        <View style={{ gap: S.md }}>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: sidebarCollapsed() ? "center" : "space-between",
              paddingHorizontal: sidebarCollapsed() ? 0 : 4,
              gap: 8,
            }}
          >
            {!sidebarCollapsed() ? (
              <View style={{ flexDirection: "row", alignItems: "center", gap: 9 }}>
                <Image
                  src={hoshinaAvatar}
                  style={{ width: 28, height: 28, borderRadius: R.sm }}
                />
                <View>
                  <Text
                    style={{
                      fontSize: 15,
                      fontWeight: "700",
                      color: pal().textPrimary,
                      letterSpacing: -0.2,
                    }}
                  >
                    星奈小筑
                  </Text>
                  <Text style={{ fontSize: 11, color: pal().textTertiary }}>
                    Hoshina Studio
                  </Text>
                </View>
              </View>
            ) : null}
            <Button
              accessibilityLabel={sidebarCollapsed() ? "展开侧边栏" : "收起侧边栏"}
              onPress={() => sidebarCollapsed.set(!sidebarCollapsed())}
              style={{
                width: 30,
                height: 30,
                borderRadius: R.sm,
                alignItems: "center",
                justifyContent: "center",
              }}
            >
              <Text style={{ fontSize: 14, color: pal().textSecondary }}>
                {sidebarCollapsed() ? "»" : "«"}
              </Text>
            </Button>
          </View>

          {/* Everyday Primary Navigation */}
          <View style={{ gap: 3 }}>
            {PRIMARY_NAV.map((item) => {
              const active = route() === item.id;
              return (
                <Button
                  selected={active}
                  onPress={() => route.set(item.id)}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: sidebarCollapsed() ? "center" : "flex-start",
                    gap: 10,
                    backgroundColor: active ? pal().accentSoft : "transparent",
                    borderRadius: R.md,
                    paddingHorizontal: sidebarCollapsed() ? 0 : 10,
                    paddingVertical: 9,
                    minHeight: 38,
                  }}
                >
                  <Text style={{ fontSize: 15, color: active ? pal().accent : pal().textSecondary }}>
                    {item.icon}
                  </Text>
                  {!sidebarCollapsed() ? (
                    <Text
                      style={{
                        fontSize: 14,
                        fontWeight: active ? "600" : "500",
                        color: active ? pal().accent : pal().textPrimary,
                      }}
                    >
                      {item.label}
                    </Text>
                  ) : null}
                </Button>
              );
            })}
          </View>

          {/* Quiet Advanced Tools */}
          <View style={{ gap: 3, paddingTop: 4 }}>
            {!sidebarCollapsed() ? (
              <Text
                style={{
                  fontSize: 11,
                  fontWeight: "600",
                  color: pal().textTertiary,
                  paddingHorizontal: 10,
                  paddingBottom: 3,
                }}
              >
                高级工具
              </Text>
            ) : null}
            {ADVANCED_NAV.map((item) => {
              const active =
                route() === item.id ||
                (item.id === "publications" && route() === "editor");
              return (
                <Button
                  selected={active}
                  onPress={() => route.set(item.id)}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: sidebarCollapsed() ? "center" : "flex-start",
                    gap: 10,
                    backgroundColor: active ? pal().accentSoft : "transparent",
                    borderRadius: R.md,
                    paddingHorizontal: sidebarCollapsed() ? 0 : 10,
                    paddingVertical: 8,
                    minHeight: 34,
                  }}
                >
                  <Text style={{ fontSize: 13, color: active ? pal().accent : pal().textTertiary }}>
                    {item.icon}
                  </Text>
                  {!sidebarCollapsed() ? (
                    <Text
                      style={{
                        fontSize: 13,
                        fontWeight: active ? "600" : "500",
                        color: active ? pal().accent : pal().textSecondary,
                      }}
                    >
                      {item.label}
                    </Text>
                  ) : null}
                </Button>
              );
            })}
          </View>
        </View>

        {/* Minimal Status & Appearance Footer */}
        <View
          style={{
            borderTopWidth: 1,
            borderColor: pal().borderSubtle,
            paddingTop: 10,
            gap: 8,
            alignItems: sidebarCollapsed() ? "center" : "stretch",
          }}
        >
          {!sidebarCollapsed() ? (
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                paddingHorizontal: 4,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <View
                  style={{
                    width: 7,
                    height: 7,
                    borderRadius: R.pill,
                    backgroundColor: trayRunning() ? pal().okDot : pal().textTertiary,
                  }}
                />
                <Text style={{ fontSize: 12, fontWeight: "500", color: pal().textSecondary }}>
                  {trayRunning() ? "已连接" : "未连接"}
                </Text>
              </View>
              <Text style={{ fontSize: 11, color: pal().textTertiary }}>
                v{CoreRuntime.version()}
              </Text>
            </View>
          ) : null}

          <Button
            onPress={cycleAppearance}
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: pal().bgTertiary,
              borderRadius: R.sm,
              paddingHorizontal: sidebarCollapsed() ? 6 : 10,
              paddingVertical: 6,
              minHeight: 32,
            }}
          >
            <Text style={{ fontSize: 12, fontWeight: "500", color: pal().textSecondary }}>
              {sidebarCollapsed()
                ? appearanceMode() === "dark"
                  ? "☾"
                  : appearanceMode() === "light"
                    ? "☀"
                    : "◐"
                : `外观：${appearanceLabel(appearanceMode())}`}
            </Text>
          </Button>
        </View>
      </View>

      <View
        style={{
          flex: 1,
          backgroundColor: pal().bgCanvas,
          paddingTop: tb.height > 0 ? 12 : 0,
        }}
      >
        {renderPage()}
      </View>
    </View>
  );
}

mount(() =>
  platform.os === "android" || platform.os === "ios" ? (
    <App />
  ) : (
    <Window
      id="main"
      title="星奈小筑 · Hoshina Studio"
      defaultSize={{ width: 1160, height: 760 }}
      minSize={{ width: 720, height: 520 }}
      backdrop="window"
      titleBar={{ style: "hidden", height: 44 }}
      closeOnPress={!closeToTrayEnabled()}
      ref={(w) => {
        mainWindowRef = w;
      }}
      onClosePress={() => {
        if (closeToTrayEnabled()) {
          mainWindowRef?.hide();
        }
      }}
    >
      {App}
    </Window>
  ),
);
