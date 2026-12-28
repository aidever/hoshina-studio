package dev.hoshina.studio

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.VpnService
import android.os.Build
import android.os.Bundle

/**
 * Android host Activity bridging NSH's Android View with Android's VpnService permission flow.
 */
class MainActivity : Activity() {

    companion object {
        private const val REQ_VPN_PREPARE = 2001
        private const val REQ_NOTIFICATIONS = 2002
        const val EXTRA_AUTO_REQUEST_VPN = "auto_request_vpn"
    }

    private var pendingApiBase: String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        requestNotificationPermissionIfNeeded()

        if (intent?.getBooleanExtra(EXTRA_AUTO_REQUEST_VPN, false) == true) {
            requestStartVpn(null)
        }
    }

    /**
     * Requests Android system VPN permission (`VpnService.prepare`) and starts `HoshinaVpnService`.
     */
    fun requestStartVpn(apiBaseUrl: String?) {
        pendingApiBase = apiBaseUrl
        val prepareIntent = VpnService.prepare(this)
        if (prepareIntent != null) {
            @Suppress("DEPRECATION")
            startActivityForResult(prepareIntent, REQ_VPN_PREPARE)
        } else {
            launchVpnService(apiBaseUrl)
        }
    }

    fun requestStopVpn() {
        val intent = Intent(this, HoshinaVpnService::class.java).apply {
            action = HoshinaVpnService.ACTION_STOP
        }
        startService(intent)
    }

    @Deprecated("Handled for minimal dependency compatibility")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_VPN_PREPARE && resultCode == RESULT_OK) {
            launchVpnService(pendingApiBase)
        }
    }

    private fun launchVpnService(apiBaseUrl: String?) {
        val intent = Intent(this, HoshinaVpnService::class.java).apply {
            action = HoshinaVpnService.ACTION_START
            if (!apiBaseUrl.isNullOrBlank()) {
                putExtra(HoshinaVpnService.EXTRA_API_BASE, apiBaseUrl)
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(intent)
        } else {
            startService(intent)
        }
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_NOTIFICATIONS)
            }
        }
    }
}
