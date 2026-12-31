package io.idolfestive.server.data

import android.content.Context
import org.json.JSONObject
import java.io.File
import java.time.Instant

enum class AppThemeMode(val wire: String) {
    System("system"),
    Light("light"),
    Dark("dark");

    companion object {
        fun fromWire(raw: String?): AppThemeMode =
            entries.firstOrNull { it.wire.equals(raw?.trim(), ignoreCase = true) } ?: System
    }
}

enum class AppMode(val wire: String) {
    Standalone("standalone"),
    Client("client");

    companion object {
        fun fromWire(raw: String?): AppMode =
            entries.firstOrNull { it.wire.equals(raw?.trim(), ignoreCase = true) } ?: Standalone
    }
}

data class AppSettingsState(
    val setupCompleted: Boolean = false,
    val nonMonetizationAgreed: Boolean = false,
    val androidTermsAgreed: Boolean = false,
    val appMode: AppMode = AppMode.Standalone,
    val bindAddress: String = "127.0.0.1:8080",
    val regionMode: String = "en",
    val timezone: String = "Asia/Tokyo",
    val allowLocalTelemetry: Boolean = false,
    val crashRetentionDays: Int = 14,
    val preferExternalTermux: Boolean = true,
    val themeMode: AppThemeMode = AppThemeMode.System,
    val dynamicColor: Boolean = false,
    val remotePairingBlob: String = "",
    val remoteHostOverride: String = "",
    val remotePortOverride: Int = 0,
)

class AppPreferences(private val context: Context) {
    private val prefs = context.getSharedPreferences("idolfestive_server_prefs", Context.MODE_PRIVATE)

    /** App-internal ext4/f2fs workspace directory (/data/data/io.idolfestive.server/files). */
    val workspaceDir: File
        get() = context.filesDir

    fun load(): AppSettingsState = AppSettingsState(
        setupCompleted = prefs.getBoolean("setup_completed", false),
        nonMonetizationAgreed = prefs.getBoolean("non_monetization_agreed", false),
        androidTermsAgreed = prefs.getBoolean("android_terms_agreed", false),
        appMode = AppMode.fromWire(prefs.getString("app_mode", "standalone")),
        bindAddress = prefs.getString("bind_address", "127.0.0.1:8080") ?: "127.0.0.1:8080",
        regionMode = prefs.getString("region_mode", "en") ?: "en",
        timezone = prefs.getString("timezone", "Asia/Tokyo") ?: "Asia/Tokyo",
        allowLocalTelemetry = prefs.getBoolean("allow_local_telemetry", false),
        crashRetentionDays = prefs.getInt("crash_retention_days", 14).coerceIn(1, 365),
        preferExternalTermux = prefs.getBoolean("prefer_external_termux", true),
        themeMode = AppThemeMode.fromWire(prefs.getString("theme_mode", "system")),
        dynamicColor = prefs.getBoolean("dynamic_color", false),
        remotePairingBlob = prefs.getString("remote_pairing_blob", "") ?: "",
        remoteHostOverride = prefs.getString("remote_host_override", "") ?: "",
        remotePortOverride = prefs.getInt("remote_port_override", 0),
    )

    fun save(state: AppSettingsState) {
        prefs.edit()
            .putBoolean("setup_completed", state.setupCompleted)
            .putBoolean("non_monetization_agreed", state.nonMonetizationAgreed)
            .putBoolean("android_terms_agreed", state.androidTermsAgreed)
            .putString("app_mode", state.appMode.wire)
            .putString("bind_address", state.bindAddress.trim().ifEmpty { "127.0.0.1:8080" })
            .putString("region_mode", state.regionMode)
            .putString("timezone", state.timezone.trim().ifEmpty { "Asia/Tokyo" })
            .putBoolean("allow_local_telemetry", state.allowLocalTelemetry)
            .putInt("crash_retention_days", state.crashRetentionDays.coerceIn(1, 365))
            .putBoolean("prefer_external_termux", state.preferExternalTermux)
            .putString("theme_mode", state.themeMode.wire)
            .putBoolean("dynamic_color", state.dynamicColor)
            .putString("remote_pairing_blob", state.remotePairingBlob.trim())
            .putString("remote_host_override", state.remoteHostOverride.trim())
            .putInt("remote_port_override", state.remotePortOverride.coerceIn(0, 65535))
            .apply()

        syncToWorkspaceConfigJson(state)
    }

    /**
     * Writes matching fields into /data/data/.../files/config.json without clobbering server keys.
     * Browser Web Dashboard is always kept disabled inside the Android APK.
     */
    private fun syncToWorkspaceConfigJson(state: AppSettingsState) {
        val cfgFile = File(workspaceDir, "config.json")
        val root = try {
            if (cfgFile.isFile) JSONObject(cfgFile.readText(Charsets.UTF_8)) else JSONObject()
        } catch (_: Throwable) {
            JSONObject()
        }

        val now = Instant.now().toString()
        root.put("server_address", state.bindAddress.trim().ifEmpty { "127.0.0.1:8080" })
        root.put("timezone", state.timezone.trim().ifEmpty { "Asia/Tokyo" })
        root.put(
            "region_init_mode",
            when (state.regionMode) {
                "all" -> "all"
                "jp" -> "jp_only"
                else -> "en_only"
            }
        )
        root.put("telemetry_mode", if (state.allowLocalTelemetry) "collect" else "sink")
        root.put("crash_retention_days", state.crashRetentionDays.coerceIn(1, 365))
        root.put("web_admin_enabled", false)
        root.put("setup_completed", state.setupCompleted)
        root.put("setup_non_monetization_agreed", state.nonMonetizationAgreed)
        if (state.nonMonetizationAgreed && root.optString("setup_non_monetization_agreed_at").isEmpty()) {
            root.put("setup_non_monetization_agreed_at", now)
        }
        root.put("setup_android_terms_agreed", state.androidTermsAgreed)
        if (state.androidTermsAgreed && root.optString("setup_android_terms_agreed_at").isEmpty()) {
            root.put("setup_android_terms_agreed_at", now)
        }
        root.put("gui_theme", state.themeMode.wire)

        val tmp = File(workspaceDir, "config.json.tmp")
        tmp.writeText(root.toString(2), Charsets.UTF_8)
        tmp.renameTo(cfgFile)
    }

    fun configuredPort(state: AppSettingsState = load()): Int {
        val raw = state.bindAddress.substringAfterLast(':', "8080")
        return raw.toIntOrNull()?.takeIf { it in 1..65535 } ?: 8080
    }

    fun inspectWorkspaceSummary(): WorkspaceFileSummary {
        val dir = workspaceDir
        val hasGlDb = File(dir, "assets/db/gl").isDirectory
        val hasJpDb = File(dir, "assets/db/jp").isDirectory
        val hasStatic = File(dir, "static").isDirectory
        val hasInitJsons = File(dir, "server init jsons").isDirectory
        val hasKeys = File(dir, "privatekey.pem").isFile && File(dir, "publickey.pem").isFile
        val tarFiles = dir.listFiles { f -> f.isFile && f.name.endsWith(".tar", ignoreCase = true) }
            ?.toList().orEmpty()
        val hasUserDb = File(dir, "userdata.db").isFile
        return WorkspaceFileSummary(
            workspacePath = dir.absolutePath,
            hasGlDb = hasGlDb,
            hasJpDb = hasJpDb,
            hasStatic = hasStatic,
            hasInitJsons = hasInitJsons,
            hasKeys = hasKeys,
            hasUserDb = hasUserDb,
            tarCount = tarFiles.size,
            tarSizeBytes = tarFiles.sumOf { it.length() },
        )
    }
}

data class WorkspaceFileSummary(
    val workspacePath: String,
    val hasGlDb: Boolean,
    val hasJpDb: Boolean,
    val hasStatic: Boolean,
    val hasInitJsons: Boolean,
    val hasKeys: Boolean,
    val hasUserDb: Boolean,
    val tarCount: Int,
    val tarSizeBytes: Long,
) {
    val isServerReady: Boolean
        get() = (hasGlDb || hasJpDb) && hasStatic && hasKeys
}
