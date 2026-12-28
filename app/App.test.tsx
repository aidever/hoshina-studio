import { expect, open, test } from "nsh/test";

test("desktop layout (macos): Apple HIG shell, live meow-rs, progressive disclosure, theme toggle, and all 6 pages", async () => {
  const app = await open("./App.tsx", {
    platform: "macos",
    width: 1240,
    height: 820,
    network: "live",
  });

  // Default state: Content-first VPN page, P2P/FRP suite OFF by default
  const home = app.texts().join("\n");
  expect(home).toContain("星奈小筑");
  expect(home).toContain("代理与网络");
  expect(home).toContain("P2P/FRP 已关闭");
  expect(app.texts()).not.toContain("EasyTier P2P");
  expect(app.texts()).not.toContain("NFrp 回退");
  expect(app.texts()).not.toContain("智能切换");

  // Start embedded meow-rs directly via primary CTA against live in-process Rust backend
  await app.press("启动代理");
  await app.waitFor("meow-rs 运行中", { timeout: 5000 });
  expect(app.texts().join("\n")).toContain("meow-rs 运行中");
  expect(app.texts().join("\n")).toContain("系统代理");

  // Live proxy mode switch via SegmentedControl (Rule -> Global -> Rule)
  await app.press("全局 Global");
  await app.waitFor("代理模式已切换为 GLOBAL", { timeout: 5000 });
  await app.press("规则 Rule");
  await app.waitFor("代理模式已切换为 RULE", { timeout: 5000 });

  // Progressive disclosure: expand kernel options and opt into P2P/FRP suite via native Switch
  await app.press("配置来源与内核选项");
  await app.waitFor("开启 EasyTier P2P / NFrp 穿透套件", { timeout: 5000 });
  await app.press("开启 P2P / FRP 穿透套件");
  await app.waitFor("EasyTier P2P", { timeout: 5000 });

  // Verify P2P, NFrp, and Failover sub-tabs once enabled
  await app.press("EasyTier P2P");
  expect(app.texts().join("\n")).toContain("EasyTier P2P 通道（内嵌 v2.7.2 · 无 TUN 纯用户态）");
  await app.press("NFrp 回退");
  expect(app.texts().join("\n")).toContain("NFrp（Rust-Frp）回退隧道");
  await app.press("智能切换");
  expect(app.texts().join("\n")).toContain("智能双通道切换（P2P 优先 → NFrp 自动回退）");

  // Turning off tunnel suite hides tunnel tabs and returns to nodes
  await app.press("开启 P2P / FRP 穿透套件");
  await app.waitFor("P2P/FRP 已关闭", { timeout: 5000 });
  expect(app.texts().join("\n")).not.toContain("EasyTier P2P 通道（内嵌 v2.7.2 · 无 TUN 纯用户态）");

  // Stop embedded meow-rs cleanly
  await app.press("停止代理");
  await app.waitFor("meow-rs 已停止", { timeout: 5000 });
  expect(app.texts().join("\n")).toContain("meow-rs 已停止");

  // Navigate remaining 5 workspace pages via Liquid Glass sidebar
  await app.press("外部来源");
  expect(app.texts().join("\n")).toContain("管理外部机场订阅链接、定时刷新周期与本地节点缓存");

  await app.press("订阅发布");
  expect(app.texts().join("\n")).toContain("聚合外部来源、套用共享底稿与 Boa JavaScript 规则脚本，生成可订阅的 Clash YAML");

  await app.press("配置编辑器");
  expect(app.texts().join("\n")).toContain("新建发布配置");

  await app.press("AI / MCP");
  expect(app.texts().join("\n")).toContain("Streamable HTTP MCP 服务端，所有复制操作均直连跨平台原生剪贴板");

  await app.press("系统设置");
  await app.waitFor("桌面端系统适配（macOS / Windows / Linux）", { timeout: 5000 });
  const settingsText = app.texts().join("\n");
  expect(settingsText).toContain("外观与内核连接");
  expect(settingsText).toContain("桌面端系统适配（macOS / Windows / Linux）");
  expect(settingsText).toContain("Android 系统适配（VpnService / 分应用代理 / 快捷磁贴）");

  // Test Light / Dark / System appearance SegmentedControl
  await app.press("深色");
  await app.press("浅色");
  await app.press("跟随系统");
});

test("mobile layout (android): Liquid Glass tab bar, Android VpnService Settings, and editor flow", async () => {
  const app = await open("./App.tsx", {
    platform: "android",
    width: 390,
    height: 844,
    network: "live",
  });

  await app.waitFor("Android VpnService 待命", { timeout: 5000 });
  expect(app.texts().join("\n")).toContain("代理与网络");

  await app.press("来源");
  expect(app.texts().join("\n")).toContain("外部来源");

  await app.press("订阅");
  expect(app.texts().join("\n")).toContain("订阅发布");

  await app.press("+ 新建发布配置");
  expect(app.texts().join("\n")).toContain("新建发布配置");

  await app.press("MCP");
  expect(app.texts().join("\n")).toContain("AI / MCP");

  await app.press("设置");
  await app.waitFor("Android 系统适配（VpnService / 分应用代理 / 快捷磁贴）", { timeout: 5000 });
  // On Android, the Android adaptation DisclosureSection opens by default!
  await app.waitFor("仅代理列表 (allow)", { timeout: 5000 });
  await app.press("仅代理列表 (allow)");
  await app.press("保存 Android 适配配置");
  await app.waitFor("Android VpnService 分应用与 TUN 配置已保存", { timeout: 5000 });
});
