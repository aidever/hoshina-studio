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

type RouteId = "vpn" | "sources" | "publications" | "editor" | "mcp" | "settings";

const NAV_ITEMS: {
  id: RouteId;
  icon: string;
  label: string;
  short: string;
  group: "network" | "workspace";
}[] = [
  { id: "vpn", icon: "◎", label: "代理与网络", short: "代理", group: "network" },
  { id: "sources", icon: "⇣", label: "外部来源", short: "来源", group: "workspace" },
  { id: "publications", icon: "✦", label: "订阅发布", short: "订阅", group: "workspace" },
  { id: "editor", icon: "✎", label: "配置编辑器", short: "编辑", group: "workspace" },
  { id: "mcp", icon: "⌘", label: "AI / MCP", short: "MCP", group: "workspace" },
  { id: "settings", icon: "⚙", label: "系统设置", short: "设置", group: "workspace" },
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

  // Android / Mobile native BackHandler adaptation (FlClash-style navigation stack)
  if (isMobile) {
    effect(() => {
      try {
        return BackHandler.on("press", () => {
          if (route() === "editor") {
            editingProfile.set(null);
            route.set("publications");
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
      } catch {
        // ignore in test/headless mode
      }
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
            } catch {
              // ignore if already stopped
            }
          }),
        );
      } catch {
        // ignore off standalone desktop
      }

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
        } catch {
          // ignore transient poll errors
        }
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
            ? `Hoshina Studio · 运行中 (${mode.toUpperCase()}${sysProxyOn ? " · 系统代理" : ""})`
            : "Hoshina Studio · 星奈小筑",
          menu: [
            {
              label: "显示主窗口",
              onSelect: () => showMainWindow(),
            },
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
                  label: "规则模式 (Rule)",
                  checked: mode === "rule",
                  disabled: !running,
                  onSelect: () => {
                    api.vpnSetMode("rule").then((s) => trayMode.set(s.mode)).catch(() => {});
                  },
                },
                {
                  label: "全局模式 (Global)",
                  checked: mode === "global",
                  disabled: !running,
                  onSelect: () => {
                    api.vpnSetMode("global").then((s) => trayMode.set(s.mode)).catch(() => {});
                  },
                },
                {
                  label: "直连模式 (Direct)",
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
              label: running ? "停止代理内核" : "启动代理内核（直连）",
              onSelect: () => {
                if (running) {
                  api.vpnStop().then(() => {
                    trayRunning.set(false);
                    traySysProxy.set(false);
                  }).catch(() => {});
                } else {
                  api
                    .vpnStart({ kind: "direct", id: "direct", tun: false })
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
      } catch {
        // Tray unavailable in headless test runner
      }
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
        return <VpnPage />;
      case "sources":
        return <SourcesPage />;
      case "publications":
        return <PublicationsPage onOpenEditor={openEditor} />;
      case "editor":
        return (
          <EditorPage
            initial={editingProfile()}
            onBack={() => {
              editingProfile.set(null);
              route.set("publications");
            }}
          />
        );
      case "mcp":
        return <McpPage />;
      case "settings":
        return <SettingsPage embeddedUrl={embeddedUrl()} />;
    }
  }

  // Mobile layout (Android / iOS): Liquid Glass top bar + content + floating tab bar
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
            <View>
              <Text style={{ fontSize: 16, fontWeight: "700", color: pal().textPrimary }}>
                星奈小筑
              </Text>
              <Text style={{ fontSize: 11, color: pal().textSecondary }}>
                Hoshina Studio · v{CoreRuntime.version()}
              </Text>
            </View>
          </View>
          <Button
            onPress={cycleAppearance}
            style={{
              backgroundColor: pal().bgTertiary,
              borderRadius: R.pill,
              paddingHorizontal: 10,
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
            paddingHorizontal: 8,
            paddingVertical: 6,
            gap: 4,
          }}
        >
          {NAV_ITEMS.filter((i) => i.id !== "editor").map((item) => {
            const active =
              route() === item.id ||
              (route() === "editor" && item.id === "publications");
            return (
              <Button
                selected={active}
                onPress={() => selectMobileTab(item.id)}
                style={{
                  flex: 1,
                  minHeight: 46,
                  borderRadius: R.md,
                  backgroundColor: active ? pal().accentSoft : "transparent",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 2,
                  paddingVertical: 5,
                }}
              >
                <Text
                  style={{
                    fontSize: 14,
                    color: active ? pal().accent : pal().textSecondary,
                  }}
                >
                  {item.icon}
                </Text>
                <Text
                  style={{
                    fontSize: 11,
                    fontWeight: active ? "600" : "500",
                    color: active ? pal().accent : pal().textSecondary,
                  }}
                >
                  {item.short}
                </Text>
              </Button>
            );
          })}
        </View>
      </View>
    );
  }

  // Desktop layout (macOS arm64 / Windows amd64 / Linux amd64):
  // Apple HIG Liquid Glass collapsible sidebar + clean content canvas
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
      {/* Apple HIG Translucent Liquid Glass Sidebar */}
      <View
        macos={{ backdrop: { material: "sidebar", blending: "behindWindow" } }}
        style={{
          width: sidebarCollapsed() ? 68 : 228,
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
          {/* Brand + Sidebar Collapse Trigger */}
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
                backgroundColor: "transparent",
              }}
            >
              <Text style={{ fontSize: 14, color: pal().textSecondary }}>
                {sidebarCollapsed() ? "»" : "«"}
              </Text>
            </Button>
          </View>

          {/* Group 1: Network */}
          <View style={{ gap: 3 }}>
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
                网络与代理
              </Text>
            ) : null}
            {NAV_ITEMS.filter((i) => i.group === "network").map((item) => {
              const active = route() === item.id;
              return (
                <Button
                  selected={active}
                  onPress={() => route.set(item.id)}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: sidebarCollapsed() ? "center" : "flex-start",
                    gap: 9,
                    backgroundColor: active ? pal().accentSoft : "transparent",
                    borderRadius: R.md,
                    paddingHorizontal: sidebarCollapsed() ? 0 : 10,
                    paddingVertical: 8,
                    minHeight: 36,
                  }}
                >
                  <Text
                    style={{
                      fontSize: 14,
                      color: active ? pal().accent : pal().textSecondary,
                    }}
                  >
                    {item.icon}
                  </Text>
                  {!sidebarCollapsed() ? (
                    <Text
                      style={{
                        fontSize: 13,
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

          {/* Group 2: Studio Workspace */}
          <View style={{ gap: 3 }}>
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
                工作台
              </Text>
            ) : null}
            {NAV_ITEMS.filter((i) => i.group === "workspace").map((item) => {
              const active = route() === item.id;
              return (
                <Button
                  selected={active}
                  onPress={() => {
                    if (item.id === "editor") {
                      editingProfile.set(null);
                    }
                    route.set(item.id);
                  }}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: sidebarCollapsed() ? "center" : "flex-start",
                    gap: 9,
                    backgroundColor: active ? pal().accentSoft : "transparent",
                    borderRadius: R.md,
                    paddingHorizontal: sidebarCollapsed() ? 0 : 10,
                    paddingVertical: 8,
                    minHeight: 36,
                  }}
                >
                  <Text
                    style={{
                      fontSize: 14,
                      color: active ? pal().accent : pal().textSecondary,
                    }}
                  >
                    {item.icon}
                  </Text>
                  {!sidebarCollapsed() ? (
                    <Text
                      style={{
                        fontSize: 13,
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
        </View>

        {/* Subtle Status & Appearance Footer */}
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
                  {trayRunning() ? "内核运行中" : "内核待命"}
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

      {/* Main Content Area */}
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
      defaultSize={{ width: 1200, height: 780 }}
      minSize={{ width: 760, height: 540 }}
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
