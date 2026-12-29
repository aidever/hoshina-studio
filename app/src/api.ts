/**
 * Typed HTTP client for Hoshina Core (in-process embedded server or remote hoshina-daemon).
 */

import { signal } from "nsh";

export const apiBaseUrl = signal<string>("");

export function setApiBaseUrl(url: string) {
  apiBaseUrl.set(url.trim().replace(/\/+$/, ""));
}

async function req<T>(
  path: string,
  init: RequestInit = {},
  extraHeaders?: Record<string, string>,
): Promise<T> {
  const base = apiBaseUrl();
  if (!base) {
    throw new Error("核心服务尚未就绪");
  }
  const headers: Record<string, string> = {
    ...(init.body ? { "Content-Type": "application/json" } : {}),
    ...(extraHeaders ?? {}),
  };
  const resp = await fetch(`${base}${path}`, {
    ...init,
    headers,
  });
  const text = await resp.text();
  let parsed: any = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = text;
    }
  }
  if (!resp.ok) {
    const msg =
      (parsed && typeof parsed === "object" && (parsed.message || parsed.error)) ||
      `请求失败 (${resp.status})`;
    throw new Error(String(msg));
  }
  return parsed as T;
}

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

export interface Traffic {
  upload: number;
  download: number;
  total: number;
  remaining: number;
}

export interface SourceError {
  category: string;
  http_status?: number;
  summary: string;
}

export interface Subscription {
  id: string;
  url: string;
  name: string;
  display_name_override?: string | null;
  keep_proxy_groups: boolean;
  auto_update_hours: number;
  created_at: string;
  updated_at: string;
  last_update_attempt?: string | null;
  status: string;
  traffic?: Traffic | null;
  nodes_count: number;
  last_error?: SourceError | null;
}

export interface NodeFilter {
  enabled: boolean;
  mode: "include" | "exclude" | string;
  pattern: string;
  ignore_case: boolean;
}

export interface Profile {
  id: string;
  name: string;
  subscription_ids: string[];
  yaml_config: Record<string, unknown>;
  template_mode: "independent" | "reuse" | "merge";
  script: string;
  node_filters?: NodeFilter[] | null;
  subscription_token?: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface Settings {
  base_url: string;
  template: Record<string, unknown>;
  subscription_proxy_enabled: boolean;
  subscription_http_proxy?: string | null;
}

export interface VpnSelection {
  kind: "subscription" | "profile" | "direct" | string;
  id: string;
  profile?: string | null;
  tun?: boolean;
}

export interface VpnPreferences {
  auto_start: boolean;
  mixed_port: number;
  allow_lan: boolean;
  allow_inbound_loopback: boolean;
  enable_tunnel_suite: boolean;
  enable_bridge: boolean;
}

export interface VpnSnapshot {
  state: string;
  core: string;
  core_version: string;
  subscription_name?: string | null;
  selection?: VpnSelection | null;
  mixed_port?: number | null;
  bridge_port?: number | null;
  allow_lan: boolean;
  mode: string;
  up_rate: number;
  down_rate: number;
  up_total: number;
  down_total: number;
  active_connections: number;
  error?: string | null;
}

export interface VpnGroup {
  name: string;
  type: string;
  now?: string | null;
  all: string[];
  members: { name: string; type: string; delay: number | null }[];
  selectable: boolean;
}

export interface VpnLog {
  id: number;
  time: string;
  level: string;
  message: string;
}

export interface P2pConfig {
  enabled: boolean;
  auto_start: boolean;
  role: "exit_node" | "client" | string;
  hostname: string;
  network_name: string;
  network_secret: string;
  virtual_ip: string;
  target_virtual_ip: string;
  listen_port: number;
  public_peers: string[];
  client_socks5_port: number;
  bridge_port: number;
  bridge_cipher: string;
  bridge_password: string;
  bridge_target_proxy: string;
  no_tun: boolean;
}

export interface P2pPeerStatus {
  hostname: string;
  ipv4: string;
  cost: number;
  latency_ms: number;
  tunnel_proto: string;
  nat_type: string;
  is_p2p: boolean;
}

export interface P2pStatus {
  state: string;
  role: string;
  hostname: string;
  virtual_ip: string;
  network_name: string;
  listen_port: number;
  bridge_port: number;
  client_socks5_port: number;
  peers: P2pPeerStatus[];
  p2p_connected: boolean;
  error?: string | null;
}

export interface P2pClientConfig {
  easytier_cli: string;
  clash_proxy_yaml: string;
  failover_group_yaml: string;
  summary: string;
}

export interface NfrpConfig {
  enabled: boolean;
  auto_start: boolean;
  server_addr: string;
  server_port: number;
  token: string;
  wire_version: "v1" | "v2" | string;
  proxy_name: string;
  remote_port: number;
  local_port: number;
  client_id: string;
}

export interface NfrpStatus {
  state: string;
  server: string;
  wire_version: string;
  proxy_name: string;
  remote_port: number;
  local_port: number;
  run_id?: string | null;
  work_conns_served: number;
  reconnects: number;
  error?: string | null;
}

export interface FailoverConfig {
  enabled: boolean;
  auto_start: boolean;
  mode: "auto" | "p2p" | "nfrp" | string;
  listen_port: number;
  p2p_socks5_port: number;
  p2p_target: string;
  nfrp_target: string;
  probe_interval_secs: number;
}

export interface FailoverStatus {
  state: string;
  mode: string;
  active_path: string;
  listen_addr?: string | null;
  p2p_healthy: boolean;
  p2p_latency_ms?: number | null;
  nfrp_healthy: boolean;
  nfrp_latency_ms?: number | null;
  switches: number;
  connections_total: number;
  last_error?: string | null;
}

export interface McpIndex {
  enabled: boolean;
  endpoint?: string | null;
  connections: any[];
  changes?: any[];
  audit?: any[];
  idp_warning?: string;
}

export interface AndroidVpnConfig {
  per_app_mode: "all" | "bypass" | "allow" | string;
  package_list: string[];
  bypass_lan: boolean;
  allow_bypass: boolean;
  mtu: number;
  ipv4_address: string;
  dns_servers: string[];
  enable_ipv6: boolean;
  notification_title: string;
  auto_connect_on_boot: boolean;
  quick_tile_enabled: boolean;
}

export interface PlatformConfig {
  system_proxy_enabled: boolean;
  system_proxy_auto_enable: boolean;
  system_proxy_bypass: string[];
  auto_launch: boolean;
  close_to_tray: boolean;
  tun_enabled: boolean;
  tun_stack: "mixed" | "system" | "gvisor" | string;
  tun_dns_hijack: boolean;
  tun_strict_route: boolean;
  android: AndroidVpnConfig;
}

export interface PlatformStatus {
  os: string;
  arch: string;
  desktop_env: string;
  system_proxy_supported: boolean;
  system_proxy_active: boolean;
  system_proxy_endpoint?: string | null;
  system_proxy_backend: string;
  auto_launch_supported: boolean;
  auto_launch_enabled: boolean;
  close_to_tray_supported: boolean;
  tun_privileged: boolean;
  wintun_present?: boolean | null;
  tun_privilege_hint: string;
  service_script_title: string;
  service_script: string;
  shell_proxy_export: string;
  android_bridge: {
    tun_fd_attached: boolean;
    protect_registered: boolean;
  };
}

export interface SysProxyApplyResult {
  supported: boolean;
  active: boolean;
  backend: string;
  message: string;
}

export interface QuickImportResponse {
  imported: Subscription[];
  refreshed: Subscription[];
  failed: { url: string; error: string }[];
  default_profile?: Profile | null;
  vpn: VpnSnapshot;
}

export interface RulePresets {
  auto_speedtest: boolean;
  filter_info_nodes: boolean;
  region_groups: boolean;
  ai_media_groups: boolean;
  china_direct: boolean;
  lan_direct: boolean;
  ad_block: boolean;
}

export interface TunnelPairInfo {
  enabled: boolean;
  role: string;
  pair_code: string;
  p2p_status: P2pStatus;
  nfrp_status: NfrpStatus;
  failover_status: FailoverStatus;
  clash_snippet: P2pClientConfig;
}

export interface DaemonConnectInfo {
  lan_ip: string;
  base_url: string;
  connect_uri: string;
  default_sub_url: string;
}

export interface AuthorizeTunResult {
  ok: boolean;
  tun_privileged: boolean;
  message: string;
  fallback_script?: string | null;
}

export interface PrivilegeInfo {
  os: string;
  tun_privileged: boolean;
  wintun_present?: boolean | null;
  hint: string;
  service_script_title: string;
  service_script: string;
}

// ---------------------------------------------------------------------------
// API calls
// ---------------------------------------------------------------------------

export const api = {
  health: () => req<{ ok: boolean; core: string; version: string }>("/api/health"),

  // VPN (meow-rs)
  vpnStatus: () => req<VpnSnapshot>("/api/vpn/status"),
  vpnPreferences: () => req<VpnPreferences>("/api/vpn/preferences"),
  saveVpnPreferences: (p: VpnPreferences) =>
    req<VpnPreferences>("/api/vpn/preferences", {
      method: "PUT",
      body: JSON.stringify(p),
    }),
  vpnStart: (sel: VpnSelection) =>
    req<VpnSnapshot>("/api/vpn/start", {
      method: "POST",
      body: JSON.stringify(sel),
    }),
  vpnStop: () => req<VpnSnapshot>("/api/vpn/stop", { method: "POST" }),
  vpnSetMode: (mode: "rule" | "global" | "direct") =>
    req<VpnSnapshot>("/api/vpn/mode", {
      method: "PUT",
      body: JSON.stringify({ mode }),
    }),
  vpnNodes: () => req<{ groups: VpnGroup[]; proxies: any[] }>("/api/vpn/nodes"),
  vpnChooseNode: (group: string, node: string) =>
    req<void>("/api/vpn/nodes", {
      method: "PUT",
      body: JSON.stringify({ group, node }),
    }),
  vpnTestDelay: (name: string) =>
    req<{ name: string; delay: number | null; ok: boolean; error?: string }>(
      "/api/vpn/delay",
      { method: "POST", body: JSON.stringify({ name }) },
    ),
  vpnConnections: () =>
    req<{ uploadTotal: number; downloadTotal: number; connections: any[] }>(
      "/api/vpn/connections",
    ),
  vpnCloseConnection: (id: string) =>
    req<void>(`/api/vpn/connections/${encodeURIComponent(id)}`, {
      method: "DELETE",
    }),
  vpnCheck: (url: string) =>
    req<{ ok: boolean; status?: number; latency_ms: number; error?: string }>(
      "/api/vpn/check",
      { method: "POST", body: JSON.stringify({ url }) },
    ),
  vpnLogs: () => req<VpnLog[]>("/api/vpn/logs"),
  vpnClearLogs: () => req<void>("/api/vpn/logs", { method: "DELETE" }),

  // EasyTier P2P
  p2pGetConfig: () => req<P2pConfig>("/api/vpn/p2p/config"),
  p2pSaveConfig: (cfg: P2pConfig) =>
    req<P2pConfig>("/api/vpn/p2p/config", {
      method: "PUT",
      body: JSON.stringify(cfg),
    }),
  p2pStart: (cfg?: P2pConfig) =>
    req<P2pStatus>("/api/vpn/p2p/start", {
      method: "POST",
      body: JSON.stringify(cfg ?? null),
    }),
  p2pStop: () => req<P2pStatus>("/api/vpn/p2p/stop", { method: "POST" }),
  p2pStatus: () => req<P2pStatus>("/api/vpn/p2p/status"),
  p2pClientConfig: () => req<P2pClientConfig>("/api/vpn/p2p/client-config"),

  // NFrp fallback
  nfrpGetConfig: () => req<NfrpConfig>("/api/vpn/nfrp/config"),
  nfrpSaveConfig: (cfg: NfrpConfig) =>
    req<NfrpConfig>("/api/vpn/nfrp/config", {
      method: "PUT",
      body: JSON.stringify(cfg),
    }),
  nfrpStart: (cfg?: NfrpConfig) =>
    req<NfrpStatus>("/api/vpn/nfrp/start", {
      method: "POST",
      body: JSON.stringify(cfg ?? null),
    }),
  nfrpStop: () => req<NfrpStatus>("/api/vpn/nfrp/stop", { method: "POST" }),
  nfrpStatus: () => req<NfrpStatus>("/api/vpn/nfrp/status"),

  // Failover
  failoverGetConfig: () => req<FailoverConfig>("/api/vpn/failover/config"),
  failoverSaveConfig: (cfg: FailoverConfig) =>
    req<FailoverConfig>("/api/vpn/failover/config", {
      method: "PUT",
      body: JSON.stringify(cfg),
    }),
  failoverStart: (cfg?: FailoverConfig) =>
    req<FailoverStatus>("/api/vpn/failover/start", {
      method: "POST",
      body: JSON.stringify(cfg ?? null),
    }),
  failoverStop: () => req<FailoverStatus>("/api/vpn/failover/stop", { method: "POST" }),
  failoverStatus: () => req<FailoverStatus>("/api/vpn/failover/status"),
  failoverSwitch: (mode: "auto" | "p2p" | "nfrp") =>
    req<FailoverStatus>("/api/vpn/failover/switch", {
      method: "POST",
      body: JSON.stringify({ mode }),
    }),

  // Zero-Config Home-Tunnel Pairing
  tunnelPairCode: () => req<TunnelPairInfo>("/api/vpn/tunnel/pair-code"),
  tunnelHost: (nfrpUri?: string, startNow = true, publicPeers?: string[]) =>
    req<TunnelPairInfo>("/api/vpn/tunnel/host", {
      method: "POST",
      body: JSON.stringify({
        nfrp_uri: nfrpUri?.trim() || null,
        public_peers: publicPeers,
        start_now: startNow,
      }),
    }),
  tunnelJoin: (pairCode: string, startNow = true) =>
    req<TunnelPairInfo>("/api/vpn/tunnel/join", {
      method: "POST",
      body: JSON.stringify({ pair_code: pairCode, start_now: startNow }),
    }),
  tunnelStopAll: () =>
    req<TunnelPairInfo>("/api/vpn/tunnel/stop-all", { method: "POST" }),

  // Visual Rule Presets & Daemon Pairing
  getRulePresets: () => req<RulePresets>("/api/rules/presets"),
  saveRulePresets: (presets: RulePresets) =>
    req<RulePresets>("/api/rules/presets", {
      method: "PUT",
      body: JSON.stringify(presets),
    }),
  daemonConnectUri: () => req<DaemonConnectInfo>("/api/daemon/connect-uri"),
  authorizeTun: () =>
    req<AuthorizeTunResult>("/api/platform/tun/authorize", { method: "POST" }),

  // Sources & One-Shot Quick Import
  listSources: () => req<Subscription[]>("/api/subscriptions"),
  quickImportSubscriptions: (text: string, autoStart = true) =>
    req<QuickImportResponse>("/api/subscriptions/quick-import", {
      method: "POST",
      body: JSON.stringify({ text, auto_start: autoStart }),
    }),
  createSource: (payload: {
    id: string;
    url: string;
    name?: string;
    keep_proxy_groups?: boolean;
    auto_update_hours?: number;
  }) =>
    req<Subscription>("/api/subscriptions", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  updateSource: (
    id: string,
    payload: {
      url: string;
      name?: string;
      keep_proxy_groups?: boolean;
      auto_update_hours?: number;
    },
  ) =>
    req<Subscription>(`/api/subscriptions/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  deleteSource: (id: string) =>
    req<void>(`/api/subscriptions/${encodeURIComponent(id)}`, {
      method: "DELETE",
    }),
  refreshSource: (id: string) =>
    req<Subscription>(`/api/subscriptions/${encodeURIComponent(id)}/refresh`, {
      method: "POST",
    }),
  refreshAllSources: () => req<any>("/api/subscriptions/refresh", { method: "POST" }),
  sourceNodes: (id: string) =>
    req<any[]>(`/api/subscriptions/${encodeURIComponent(id)}/nodes`),

  // Profiles (星笺订阅)
  listProfiles: () => req<Profile[]>("/api/profiles"),
  createProfile: (p: Profile) =>
    req<Profile>("/api/profiles", {
      method: "POST",
      body: JSON.stringify(p),
    }),
  updateProfile: (id: string, p: Profile) =>
    req<Profile>(`/api/profiles/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(p),
    }),
  deleteProfile: (id: string) =>
    req<void>(`/api/profiles/${encodeURIComponent(id)}`, {
      method: "DELETE",
    }),
  testProfile: (id: string, profileName: string) =>
    req<{
      nodes_count: number;
      warnings: string[];
      logs: any;
      output: Record<string, unknown>;
    }>(`/api/profiles/${encodeURIComponent(id)}/test`, {
      method: "POST",
      body: JSON.stringify({ profile: profileName }),
    }),
  profileHistory: (id: string) =>
    req<{ revision: number; saved_at: string; name: string }[]>(
      `/api/profiles/${encodeURIComponent(id)}/history`,
    ),
  restoreProfile: (id: string, revision: number) =>
    req<Profile>(
      `/api/profiles/${encodeURIComponent(id)}/history/${revision}/restore`,
      { method: "POST" },
    ),

  // Settings (小筑设置)
  getSettings: () => req<Settings>("/api/settings"),
  saveSettings: (s: Settings) =>
    req<Settings>("/api/settings", {
      method: "PUT",
      body: JSON.stringify(s),
    }),
  clearCache: () => req<void>("/api/cache", { method: "DELETE" }),

  // Cross-Platform OS Adaptations (Clash Verge Rev desktop + FlClash Android)
  platformStatus: () => req<PlatformStatus>("/api/platform/status"),
  platformConfig: () => req<PlatformConfig>("/api/platform/config"),
  savePlatformConfig: (cfg: PlatformConfig) =>
    req<PlatformConfig>("/api/platform/config", {
      method: "PUT",
      body: JSON.stringify(cfg),
    }),
  setSysProxy: (payload: {
    enabled: boolean;
    host?: string;
    port?: number;
    bypass?: string[];
  }) =>
    req<SysProxyApplyResult>("/api/platform/sysproxy", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  setAutoStart: (enabled: boolean) =>
    req<{ supported: boolean; enabled: boolean }>("/api/platform/autostart", {
      method: "POST",
      body: JSON.stringify({ enabled }),
    }),
  androidConfig: () => req<AndroidVpnConfig>("/api/platform/android/config"),
  saveAndroidConfig: (cfg: AndroidVpnConfig) =>
    req<AndroidVpnConfig>("/api/platform/android/config", {
      method: "PUT",
      body: JSON.stringify(cfg),
    }),
  serviceScript: () => req<PrivilegeInfo>("/api/platform/service-script"),

  // MCP (AI 助手)
  mcpIndex: () => req<McpIndex>("/api/mcp"),
  mcpToggle: (enabled: boolean) =>
    req<any>(
      "/api/mcp/toggle",
      { method: "POST", body: JSON.stringify({ enabled }) },
      { "X-Studio-MCP": "1" },
    ),
  mcpCreateConnection: (payload: Record<string, unknown>) =>
    req<any>(
      "/api/mcp/connections",
      { method: "POST", body: JSON.stringify(payload) },
      { "X-Studio-MCP": "1" },
    ),
  mcpRotateConnection: (id: string) =>
    req<any>(
      `/api/mcp/connections/${encodeURIComponent(id)}/rotate`,
      { method: "POST" },
      { "X-Studio-MCP": "1" },
    ),
  mcpRevokeConnection: (id: string) =>
    req<any>(
      `/api/mcp/connections/${encodeURIComponent(id)}/revoke`,
      { method: "POST" },
      { "X-Studio-MCP": "1" },
    ),
};
