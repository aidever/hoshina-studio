import { expect, open, test } from "nsh/test";

test("desktop layout (macos): consumer-first 3-tab Apple HIG flow, live meow-rs, and progressive disclosure", async () => {
  const app = await open("./App.tsx", {
    platform: "macos",
    width: 1240,
    height: 820,
    network: "live",
  });

  // 1. First-run Proxy page: zero-config paste box + calm controls, P2P/FRP hidden by default
  const home = app.texts().join("\n");
  expect(home).toContain("星奈小筑");
  expect(home).toContain("快速开始");
  expect(home).toContain("导入并立即连接");
  expect(home).toContain("仅直连启动");
  expect(app.texts()).not.toContain("EasyTier P2P");
  expect(app.texts()).not.toContain("NFrp 回退");
  expect(app.texts()).not.toContain("智能切换");

  // 2. Start embedded meow-rs directly via one-tap CTA against live in-process Rust backend
  await app.press("仅直连启动");
  await app.waitFor("已连接", { timeout: 5000 });
  expect(app.texts().join("\n")).toContain("断开连接");

  // 3. Live proxy mode switch via SegmentedControl (规则 / 全局 / 直连)
  await app.press("全局");
  await app.waitFor("已切换为全局代理", { timeout: 5000 });
  await app.press("规则");
  await app.waitFor("已切换为规则分流", { timeout: 5000 });

  // 4. Stop embedded meow-rs cleanly
  await app.press("断开连接");
  await app.waitFor("代理已断开", { timeout: 5000 });

  // 5. Navigate to 订阅 tab: single zero-friction paste box (no geeky ID / URL / hours inputs)
  await app.press("订阅");
  expect(app.texts().join("\n")).toContain("导入订阅");
  expect(app.texts().join("\n")).toContain("导入并启用");
  expect(app.texts().join("\n")).not.toContain("短 ID");

  // 6. Navigate to 设置 tab: clean everyday switches + collapsed advanced disclosure
  await app.press("设置");
  await app.waitFor("系统集成", { timeout: 5000 });
  const cleanSettings = app.texts().join("\n");
  expect(cleanSettings).toContain("通用");
  expect(cleanSettings).toContain("系统集成");
  expect(cleanSettings).toContain("高级功能与开发者工具");
  expect(cleanSettings).not.toContain("开启 EasyTier P2P / NFrp 内网穿透套件");

  // 7. Test Light / Dark / Auto appearance switching stays on Settings page without losing state
  await app.press("深色");
  await app.press("浅色");
  await app.press("自动");
  expect(app.texts().join("\n")).toContain("系统集成");

  // 8. Progressive disclosure: open Advanced Tools and opt into EasyTier P2P / NFrp suite
  await app.press("高级功能与开发者工具");
  await app.waitFor("开启 EasyTier P2P / NFrp 内网穿透套件", { timeout: 5000 });
  await app.press("开启 P2P / FRP 穿透套件");
  await app.waitFor("已开启 EasyTier P2P / NFrp 内网穿透套件（可在「代理」页查看）", {
    timeout: 5000,
  });

  // Verify tunnel tabs appear on Proxy page once explicitly enabled
  await app.press("代理");
  await app.waitFor("EasyTier P2P", { timeout: 5000 });
  await app.press("EasyTier P2P");
  expect(app.texts().join("\n")).toContain("EasyTier P2P 通道");
  await app.press("NFrp 回退");
  expect(app.texts().join("\n")).toContain("NFrp 回退隧道");
  await app.press("智能切换");
  expect(app.texts().join("\n")).toContain("智能双通道切换");

  // Turn P2P/FRP suite back off in Settings
  await app.press("设置");
  await app.press("高级功能与开发者工具");
  await app.waitFor("开启 EasyTier P2P / NFrp 内网穿透套件", { timeout: 5000 });
  await app.press("开启 P2P / FRP 穿透套件");
  await app.waitFor("已关闭内网穿透套件并停止相关通道", { timeout: 5000 });

  // 9. Quiet desktop sidebar advanced tools open cleanly
  await app.press("规则与脚本");
  expect(app.texts().join("\n")).toContain("订阅发布");
  await app.press("AI / MCP");
  expect(app.texts().join("\n")).toContain("AI / MCP");
});

test("mobile layout (android): clean 3-tab bar, platform-scoped settings, and advanced sub-routes", async () => {
  const app = await open("./App.tsx", {
    platform: "android",
    width: 390,
    height: 844,
    network: "live",
  });

  // Mobile Proxy screen shows clean quick-start & Android local port/VPN badge
  expect(app.texts().join("\n")).toContain("星奈小筑");
  expect(app.texts().join("\n")).toContain("快速开始");
  expect(app.texts().join("\n")).toContain("一键连接");

  // Mobile Subscriptions tab: one paste box
  await app.press("订阅");
  expect(app.texts().join("\n")).toContain("导入订阅");
  expect(app.texts().join("\n")).toContain("导入并启用");

  // Mobile Settings tab: shows Android-specific settings directly, hides desktop-only sections
  await app.press("设置");
  await app.waitFor("Android 代理设置", { timeout: 5000 });
  const mobileSettings = app.texts().join("\n");
  expect(mobileSettings).toContain("分应用代理");
  expect(mobileSettings).toContain("绕过局域网");
  expect(mobileSettings).not.toContain("关闭窗口最小化到托盘");

  // Change Android per-app mode cleanly
  await app.press("仅代理列表");
  await app.waitFor("分应用模式已更新", { timeout: 5000 });

  // Expand Advanced Tools and open AI / MCP sub-page, then navigate back
  await app.press("高级功能与开发者工具");
  await app.waitFor("打开 MCP", { timeout: 5000 });
  await app.press("打开 MCP");
  expect(app.texts().join("\n")).toContain("Streamable HTTP MCP");
  await app.press("返回");
  await app.waitFor("Android 代理设置", { timeout: 5000 });
});
