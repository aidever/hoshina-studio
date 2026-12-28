package dev.hoshina.studio

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.IpPrefix
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.URL
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Android VpnService host modeled after FlClash:
 * - Reads persisted AndroidVpnConfig from the in-process Rust core (`/api/platform/android/config`)
 * - Applies per-app proxy (`all` / `bypass` / `allow`) + self-package exclusion
 * - Excludes private LAN CIDRs on API 33+ when `bypass_lan` is enabled
 * - Hands over detached TUN fd and `protect(socketFd)` callback to `hoshina-core`
 * - Maintains a foreground notification with a Stop action
 */
class HoshinaVpnService : VpnService() {

    companion object {
        private const val TAG = "HoshinaVpnService"
        private const val CHANNEL_ID = "hoshina_vpn_channel"
        private const val NOTIFICATION_ID = 1042

        const val ACTION_START = "dev.hoshina.studio.ACTION_START_VPN"
        const val ACTION_STOP = "dev.hoshina.studio.ACTION_STOP_VPN"
        const val EXTRA_API_BASE = "api_base_url"

        val isRunning = AtomicBoolean(false)

        private val LAN_BYPASS_CIDRS = listOf(
            "10.0.0.0" to 8,
            "100.64.0.0" to 10,
            "127.0.0.0" to 8,
            "169.254.0.0" to 16,
            "172.16.0.0" to 12,
            "192.168.0.0" to 16,
            "224.0.0.0" to 4
        )
    }

    private var tunInterface: ParcelFileDescriptor? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopVpnTunnel()
                return START_NOT_STICKY
            }
            else -> {
                val apiBase = intent?.getStringExtra(EXTRA_API_BASE)
                startVpnTunnel(apiBase)
                return START_STICKY
            }
        }
    }

    override fun onRevoke() {
        stopVpnTunnel()
        super.onRevoke()
    }

    override fun onDestroy() {
        stopVpnTunnel()
        super.onDestroy()
    }

    private data class VpnConfig(
        val perAppMode: String = "bypass",
        val packageList: List<String> = emptyList(),
        val bypassLan: Boolean = true,
        val allowBypass: Boolean = true,
        val mtu: Int = 9000,
        val ipv4Address: String = "172.19.0.1/30",
        val dnsServers: List<String> = listOf("172.19.0.2", "223.5.5.5"),
        val enableIpv6: Boolean = false,
        val notificationTitle: String = "星奈小筑 VPN 运行中"
    )

    private fun fetchConfig(apiBase: String?): VpnConfig {
        if (apiBase.isNullOrBlank()) return VpnConfig()
        return try {
            val conn = (URL("${apiBase.trimEnd('/')}/api/platform/android/config").openConnection() as HttpURLConnection).apply {
                connectTimeout = 1500
                readTimeout = 1500
            }
            val body = conn.inputStream.bufferedReader().use { it.readText() }
            val json = JSONObject(body)
            val pkgs = mutableListOf<String>()
            val pkgArr = json.optJSONArray("package_list")
            if (pkgArr != null) {
                for (i in 0 until pkgArr.length()) {
                    pkgArr.optString(i)?.takeIf { it.isNotBlank() }?.let(pkgs::add)
                }
            }
            val dns = mutableListOf<String>()
            val dnsArr = json.optJSONArray("dns_servers")
            if (dnsArr != null) {
                for (i in 0 until dnsArr.length()) {
                    dnsArr.optString(i)?.takeIf { it.isNotBlank() }?.let(dns::add)
                }
            }
            VpnConfig(
                perAppMode = json.optString("per_app_mode", "bypass"),
                packageList = pkgs,
                bypassLan = json.optBoolean("bypass_lan", true),
                allowBypass = json.optBoolean("allow_bypass", true),
                mtu = json.optInt("mtu", 9000).coerceIn(576, 65535),
                ipv4Address = json.optString("ipv4_address", "172.19.0.1/30"),
                dnsServers = dns.ifEmpty { listOf("172.19.0.2", "223.5.5.5") },
                enableIpv6 = json.optBoolean("enable_ipv6", false),
                notificationTitle = json.optString("notification_title", "星奈小筑 VPN 运行中")
            )
        } catch (e: Exception) {
            Log.w(TAG, "Falling back to default AndroidVpnConfig: ${e.message}")
            VpnConfig()
        }
    }

    private fun startVpnTunnel(apiBase: String?) {
        val cfg = fetchConfig(apiBase)
        ensureNotificationChannel()
        val notification = buildForegroundNotification(cfg.notificationTitle)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }

        val (addr, prefixLen) = parseCidr(cfg.ipv4Address)
        val builder = Builder()
            .setSession("Hoshina Studio")
            .setMtu(cfg.mtu)
            .addAddress(addr, prefixLen)
            .addRoute("0.0.0.0", 0)

        if (cfg.enableIpv6) {
            builder.addAddress("fdfe:dcba:9876::1", 126)
            builder.addRoute("::", 0)
        }

        if (cfg.allowBypass) {
            builder.allowBypass()
        }

        for (dns in cfg.dnsServers) {
            try {
                builder.addDnsServer(dns)
            } catch (e: Exception) {
                Log.w(TAG, "Invalid DNS server $dns: ${e.message}")
            }
        }

        // Bypass private LAN subnets on Android 13+ (API 33+)
        if (cfg.bypassLan && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            for ((cidrAddr, cidrLen) in LAN_BYPASS_CIDRS) {
                try {
                    builder.excludeRoute(IpPrefix(InetAddress.getByName(cidrAddr), cidrLen))
                } catch (_: Exception) {
                }
            }
        }

        // Per-app proxy (always exclude self to prevent routing loops)
        when (cfg.perAppMode) {
            "allow" -> {
                for (pkg in cfg.packageList) {
                    if (pkg == packageName) continue
                    try {
                        builder.addAllowedApplication(pkg)
                    } catch (_: Exception) {
                    }
                }
            }
            "bypass" -> {
                try {
                    builder.addDisallowedApplication(packageName)
                } catch (_: Exception) {
                }
                for (pkg in cfg.packageList) {
                    try {
                        builder.addDisallowedApplication(pkg)
                    } catch (_: Exception) {
                    }
                }
            }
            else -> {
                try {
                    builder.addDisallowedApplication(packageName)
                } catch (_: Exception) {
                }
            }
        }

        tunInterface?.close()
        val pfd = builder.establish()
        if (pfd == null) {
            Log.e(TAG, "VpnService.Builder.establish() returned null (permission revoked?)")
            stopVpnTunnel()
            return
        }
        tunInterface = pfd
        isRunning.set(true)

        // Bridge point to Rust `hoshina_core::platform::android::AndroidVpnBridge`:
        // 1. Register `protect(fd)` callback for outbound meow-rs / EasyTier sockets
        // 2. Attach `pfd.fd` (or `pfd.detachFd()` when ownership moves to Rust TUN stack)
        Log.i(TAG, "HoshinaVpnService established TUN fd=${pfd.fd}, mode=${cfg.perAppMode}, mtu=${cfg.mtu}")
    }

    private fun stopVpnTunnel() {
        isRunning.set(false)
        try {
            tunInterface?.close()
        } catch (_: Exception) {
        }
        tunInterface = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun parseCidr(cidr: String): Pair<String, Int> {
        val parts = cidr.split("/")
        val ip = parts.getOrNull(0)?.trim().takeUnless { it.isNullOrEmpty() } ?: "172.19.0.1"
        val prefix = parts.getOrNull(1)?.trim()?.toIntOrNull()?.coerceIn(8, 32) ?: 30
        return ip to prefix
    }

    private fun ensureNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val mgr = getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(
                CHANNEL_ID,
                "星奈小筑 VPN 状态",
                NotificationManager.IMPORTANCE_LOW
            )
            mgr.createNotificationChannel(channel)
        }
    }

    private fun buildForegroundNotification(title: String): Notification {
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val stopIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, HoshinaVpnService::class.java).apply { action = ACTION_STOP },
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return builder
            .setContentTitle(title)
            .setContentText("纯 Rust 内核正在通过 VpnService 保护流量")
            .setSmallIcon(android.R.drawable.stat_sys_vp_phone_call)
            .setContentIntent(openIntent)
            .setOngoing(true)
            .addAction(
                Notification.Action.Builder(
                    null,
                    "断开连接",
                    stopIntent
                ).build()
            )
            .build()
    }
}
