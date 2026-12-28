import { expect, open, test } from "nsh/test";

test("desktop layout (macos): zero-form consumer UX, home-tunnel pairing, visual rules, and one-tap MCP", async () => {
  const app = await open("./App.tsx", {
    platform: "macos",
    width: 1240,
    height: 820,
    network: "live",
  });

  // 1. First-run Proxy page: zero-config paste box + calm controls, home-tunnel hidden by default
  const home = app.texts().join("\n");
  expect(home).toContain("星奈小筑");
  expect(home).toContain("快速开始");
  expect(home).toContain("导入并立即连接");
  expect(home).toContain("仅直连启动");
  expect(app.texts()).not.toContain("回家通道");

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

  // 5. Subscriptions page: single paste box + visual rule & grouping switches (NO raw JS/JSON inputs!)
  await app.press("订阅");
  expect(app.texts().join("\n")).toContain("导入订阅");
  expect(app.texts().join("\n")).toContain("导入并启用");
  expect(app.texts().join("\n")).toContain("智能分流与分组偏好");
  await app.press("智能分流与分组偏好");
  await app.waitFor("自动按地区分组（港 / 日 / 新 / 台 / 美）", { timeout: 5000 });
  await app.press("拦截常见广告");
  await app.waitFor("分流与分组规则已自动更新并生效", { timeout: 5000 });

  // 6. Settings page: visual desktop controls, one-click TUN, NO manual JSON/CIDR/script forms!
  await app.press("设置");
  await app.waitFor("系统集成", { timeout: 5000 });
  const cleanSettings = app.texts().join("\n");
  expect(cleanSettings).toContain("系统集成");
  expect(cleanSettings).toContain("TUN 虚拟网卡模式");
  expect(cleanSettings).toContain("进阶功能与跨设备协作");
  expect(cleanSettings).not.toContain("全局基础模板 JSON");

  // 7. Light / Dark / Auto appearance switching preserves route & state
  await app.press("深色");
  await app.press("浅色");
  await app.press("自动");
  expect(app.texts().join("\n")).toContain("系统集成");

  // 8. Expand Advanced Capabilities -> visual bypass presets, port selector, and Home-Tunnel switch
  await app.press("进阶功能与跨设备协作");
  await app.waitFor("开启「回家通道」（EasyTier P2P + NFrp 自动兜底）", { timeout: 5000 });
  expect(app.texts().join("\n")).toContain("本机与局域网");
  expect(app.texts().join("\n")).toContain("本地代理端口");
  await app.press("开启回家通道");
  await app.waitFor("已开启「回家通道」（可在「代理」页一键生成或粘贴配对码）", {
    timeout: 5000,
  });

  // 9. Verify unified zero-form "回家通道" tab on Proxy page (no 15+ manual P2P/NFrp inputs!)
  await app.press("代理");
  await app.waitFor("回家通道", { timeout: 5000 });
  await app.press("回家通道");
  const homeTab = app.texts().join("\n");
  expect(homeTab).toContain("本机作为家里入口（一键开启）");
  expect(homeTab).toContain("随身设备加入回家网络");
  expect(homeTab).toContain("一键加入回家网络");
  expect(homeTab).not.toContain("桥接端口");

  // Turn Home-Tunnel back off in Settings
  await app.press("设置");
  await app.press("进阶功能与跨设备协作");
  await app.waitFor("开启「回家通道」（EasyTier P2P + NFrp 自动兜底）", { timeout: 5000 });
  await app.press("开启回家通道");
  await app.waitFor("已关闭回家通道并停止相关隧道", { timeout: 5000 });

  // 10. Zero-form one-tap AI / MCP issuance
  await app.press("AI / MCP");
  expect(app.texts().join("\n")).toContain("一键生成并复制（只读排障）");
  expect(app.texts().join("\n")).toContain("一键生成并复制（管理订阅）");
  await app.press("一键生成并复制（只读排障）");
  await app.waitFor("AI 助手（只读排障） · 已就绪", { timeout: 5000 });
});

test("mobile layout (android): visual app presets, DNS presets, zero manual package/MTU/DNS inputs", async () => {
  const app = await open("./App.tsx", {
    platform: "android",
    width: 390,
    height: 844,
    network: "live",
  });

  expect(app.texts().join("\n")).toContain("星奈小筑");
  expect(app.texts().join("\n")).toContain("快速开始");

  await app.press("设置");
  await app.waitFor("Android 代理设置", { timeout: 5000 });
  const mobileSettings = app.texts().join("\n");
  expect(mobileSettings).toContain("微信 / QQ");
  expect(mobileSettings).toContain("支付宝 / 云闪付");
  expect(mobileSettings).toContain("DNS 解析策略");
  expect(mobileSettings).toContain("默认均衡");
  expect(mobileSettings).toContain("国内极速");
  expect(mobileSettings).not.toContain("关闭窗口最小化到托盘");
  expect(mobileSettings).not.toContain("分应用包名列表");

  // Toggle visual domestic app group preset & DNS preset cleanly
  await app.press("淘宝 / 京东 / 美团");
  await app.waitFor("分应用列表已更新", { timeout: 5000 });
  await app.press("国内极速");
  await app.waitFor("DNS 与 MTU 预设已切换", { timeout: 5000 });

  // Expand Advanced Tools and open AI / MCP, then navigate back
  await app.press("进阶功能与跨设备协作");
  await app.waitFor("打开 MCP", { timeout: 5000 });
  await app.press("打开 MCP");
  expect(app.texts().join("\n")).toContain("一键生成并复制（只读排障）");
  await app.press("返回");
  await app.waitFor("Android 代理设置", { timeout: 5000 });
});

test("linux desktop layout (linux): GTK shell, live meow-rs, TUN auth flow, bypass presets, and daemon URI", async () => {
  const app = await open("./App.tsx", {
    platform: "linux",
    width: 1200,
    height: 800,
    network: "live",
  });

  // 1. Proxy screen loads cleanly on Linux with quick-start + desktop system proxy badge
  const home = app.texts().join("\n");
  expect(home).toContain("星奈小筑");
  expect(home).toContain("快速开始");
  expect(home).toContain("系统代理关闭");

  // 2. Start & stop embedded meow-rs on Linux + live mode switch
  await app.press("仅直连启动");
  await app.waitFor("已连接", { timeout: 5000 });
  await app.press("全局");
  await app.waitFor("已切换为全局代理", { timeout: 5000 });
  await app.press("断开连接");
  await app.waitFor("代理已断开", { timeout: 5000 });

  // 3. Settings page on Linux: desktop system integration, TUN control, bypass presets, daemon connect URI
  await app.press("设置");
  await app.waitFor("系统集成", { timeout: 5000 });
  const settingsText = app.texts().join("\n");
  expect(settingsText).toContain("TUN 虚拟网卡模式");
  expect(settingsText).toContain("登录时自动启动");
  expect(settingsText).toContain("关闭窗口最小化到托盘");
  expect(settingsText).not.toContain("Android 代理设置");

  // 4. Advanced capabilities: Linux bypass presets & remote daemon connect string
  await app.press("进阶功能与跨设备协作");
  await app.waitFor("系统代理自动绕过场景", { timeout: 5000 });
  await app.press("企业内网域名");
  await app.waitFor("绕过场景已更新", { timeout: 5000 });

  await app.press("连接远端服务端（Docker / NAS 无头模式）");
  await app.waitFor("复制本机连接串", { timeout: 5000 });
  expect(app.texts().join("\n")).toContain("复制局域网订阅地址");
});
