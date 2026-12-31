package io.idolfestive.server.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import io.idolfestive.server.EmbeddedServerStatus
import io.idolfestive.server.ExternalServerProbe
import io.idolfestive.server.MainActivity
import io.idolfestive.server.NativeBridge
import io.idolfestive.server.R
import io.idolfestive.server.data.AppPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

data class ServiceRuntimeState(
    val embedded: EmbeddedServerStatus = EmbeddedServerStatus(),
    val externalProbe: ExternalServerProbe = ExternalServerProbe(),
    val companionModeActive: Boolean = false,
    val busy: Boolean = false,
    val statusMessage: String? = null,
)

class IdolFestiveForegroundService : Service() {
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var wakeLock: PowerManager.WakeLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopEmbeddedAndSelf()
                return START_NOT_STICKY
            }
            ACTION_START, null -> {
                ensureNotificationChannel()
                val prefs = AppPreferences(this)
                val cfg = prefs.load()
                val port = prefs.configuredPort(cfg)

                startForegroundCompat(
                    buildNotification(
                        title = "IdolFestive Server starting",
                        detail = "Listening on ${cfg.bindAddress} (${cfg.regionMode})",
                        port = port,
                    )
                )
                acquireWakeLock()

                serviceScope.launch {
                    updateState { it.copy(busy = true, statusMessage = null) }

                    // Guard against port collision when Termux is already running.
                    if (cfg.preferExternalTermux) {
                        val probeRes = NativeBridge.probeExternalServerSafe(port)
                        val probe = probeRes.data
                        if (probe != null && probe.detected) {
                            updateState {
                                it.copy(
                                    externalProbe = probe,
                                    companionModeActive = true,
                                    busy = false,
                                    statusMessage = "External ${probe.runtime ?: "Termux"} server already active on port $port; switched to Companion Mode.",
                                )
                            }
                            releaseWakeLock()
                            stopForeground(STOP_FOREGROUND_REMOVE)
                            stopSelf()
                            return@launch
                        }
                    }

                    val res = NativeBridge.startServerSafe(
                        workspaceRoot = prefs.workspaceDir.absolutePath,
                        bindAddress = cfg.bindAddress,
                        regionMode = cfg.regionMode,
                    )
                    if (res.ok && res.data != null) {
                        updateState {
                            it.copy(
                                embedded = res.data,
                                companionModeActive = false,
                                busy = false,
                                statusMessage = null,
                            )
                        }
                        val nm = getSystemService(NotificationManager::class.java)
                        nm.notify(
                            NOTIFICATION_ID,
                            buildNotification(
                                title = "IdolFestive Server running",
                                detail = "${cfg.bindAddress} | region: ${cfg.regionMode}",
                                port = port,
                            )
                        )
                    } else {
                        updateState {
                            it.copy(
                                embedded = EmbeddedServerStatus(
                                    state = "failed",
                                    lastError = res.error ?: "Failed starting server",
                                ),
                                busy = false,
                                statusMessage = res.error,
                            )
                        }
                        releaseWakeLock()
                        stopForeground(STOP_FOREGROUND_REMOVE)
                        stopSelf()
                    }
                }
            }
        }
        return START_STICKY
    }

    private fun stopEmbeddedAndSelf() {
        serviceScope.launch {
            updateState { it.copy(busy = true) }
            val res = NativeBridge.stopServerSafe()
            updateState {
                it.copy(
                    embedded = res.data ?: EmbeddedServerStatus(state = "stopped"),
                    busy = false,
                    statusMessage = null,
                )
            }
            releaseWakeLock()
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
    }

    override fun onDestroy() {
        releaseWakeLock()
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun startForegroundCompat(notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.notif_channel_name),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = getString(R.string.notif_channel_desc)
            setShowBadge(false)
        }
        nm.createNotificationChannel(channel)
    }

    private fun buildNotification(title: String, detail: String, port: Int): Notification {
        val openAppIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        val stopIntent = PendingIntent.getService(
            this,
            2,
            Intent(this, IdolFestiveForegroundService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle(title)
            .setContentText(detail)
            .setOngoing(true)
            .setContentIntent(openAppIntent)
            .addAction(0, "Open App", openAppIntent)
            .addAction(0, "Stop", stopIntent)
            .build()
    }

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return
        val pm = getSystemService(PowerManager::class.java)
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "idolfestive:server_wakelock").apply {
            setReferenceCounted(false)
            acquire()
        }
    }

    private fun releaseWakeLock() {
        try {
            if (wakeLock?.isHeld == true) {
                wakeLock?.release()
            }
        } catch (_: Throwable) {
        }
        wakeLock = null
    }

    companion object {
        const val CHANNEL_ID = "idolfestive_server_channel"
        const val NOTIFICATION_ID = 1001
        const val ACTION_START = "io.idolfestive.server.ACTION_START"
        const val ACTION_STOP = "io.idolfestive.server.ACTION_STOP"

        private val _runtimeState = MutableStateFlow(ServiceRuntimeState())
        val runtimeState: StateFlow<ServiceRuntimeState> = _runtimeState.asStateFlow()

        fun updateState(transform: (ServiceRuntimeState) -> ServiceRuntimeState) {
            _runtimeState.value = transform(_runtimeState.value)
        }

        fun refreshProbeAndStatus(context: Context) {
            val prefs = AppPreferences(context)
            val cfg = prefs.load()
            val port = prefs.configuredPort(cfg)
            val embedded = NativeBridge.getServerStatusSafe().data ?: EmbeddedServerStatus()
            val probe = NativeBridge.probeExternalServerSafe(port).data ?: ExternalServerProbe(baseUrl = "http://127.0.0.1:$port")
            val embeddedRunning = embedded.state == "running" || embedded.state == "starting"
            val companion = !embeddedRunning && probe.detected && cfg.preferExternalTermux && probe.runtime != "android-apk"
            updateState {
                it.copy(
                    embedded = embedded,
                    externalProbe = probe,
                    companionModeActive = companion,
                )
            }
        }

        fun start(context: Context) {
            val intent = Intent(context, IdolFestiveForegroundService::class.java).setAction(ACTION_START)
            context.startForegroundService(intent)
        }

        fun stop(context: Context) {
            val intent = Intent(context, IdolFestiveForegroundService::class.java).setAction(ACTION_STOP)
            context.startService(intent)
        }
    }
}
