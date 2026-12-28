package dev.hoshina.studio

import android.content.Intent
import android.net.VpnService
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

/**
 * Android Quick Settings Tile (modeled after FlClash's TileService).
 * Lets users toggle Hoshina VPN directly from the notification shade.
 */
class HoshinaTileService : TileService() {

    override fun onStartListening() {
        super.onStartListening()
        syncTileState()
    }

    override fun onClick() {
        super.onClick()
        if (HoshinaVpnService.isRunning.get()) {
            val stop = Intent(this, HoshinaVpnService::class.java).apply {
                action = HoshinaVpnService.ACTION_STOP
            }
            startService(stop)
        } else {
            // Check if the user has already granted VpnService consent
            val prepare = VpnService.prepare(this)
            if (prepare != null) {
                val launch = Intent(this, MainActivity::class.java).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    putExtra(MainActivity.EXTRA_AUTO_REQUEST_VPN, true)
                }
                startActivityAndCollapse(launch)
            } else {
                val start = Intent(this, HoshinaVpnService::class.java).apply {
                    action = HoshinaVpnService.ACTION_START
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    startForegroundService(start)
                } else {
                    startService(start)
                }
            }
        }
        syncTileState()
    }

    private fun syncTileState() {
        val tile = qsTile ?: return
        val active = HoshinaVpnService.isRunning.get()
        tile.state = if (active) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        tile.label = if (active) "星奈 VPN · 已连接" else "星奈 VPN"
        tile.updateTile()
    }
}
