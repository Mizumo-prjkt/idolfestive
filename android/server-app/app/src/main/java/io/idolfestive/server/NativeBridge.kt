package io.idolfestive.server

import org.json.JSONArray
import org.json.JSONObject

data class NativeResult<T>(
    val ok: Boolean,
    val data: T? = null,
    val error: String? = null,
)

data class EmbeddedServerStatus(
    val state: String = "stopped",
    val runtime: String = "android-apk",
    val workspaceRoot: String = "",
    val bindAddress: String = "127.0.0.1:8080",
    val regionMode: String = "en",
    val startedAtUnix: Long? = null,
    val rssMib: Double? = null,
    val lastError: String? = null,
)

data class ExternalServerProbe(
    val detected: Boolean = false,
    val baseUrl: String = "http://127.0.0.1:8080",
    val runtime: String? = null,
    val version: String? = null,
    val regionMode: String? = null,
    val bind: String? = null,
    val rsaXmlSha1: String? = null,
    val pid: Int? = null,
    val uptimeSecs: Long? = null,
)

data class RemotePublicKey(
    val sha1: String,
    val pem: String,
)

data class ImportReceiverStatus(
    val running: Boolean = false,
    val bindAddress: String = "",
    val pin: String? = null,
    val allowLan: Boolean = false,
    val filesReceived: Long = 0,
    val bytesReceived: Long = 0,
    val lastFile: String? = null,
)

data class UserBackupCreateReport(
    val archivePath: String,
    val archiveSizeBytes: Long,
    val filesIncluded: List<String>,
    val excludesCopyrightedAssets: Boolean,
)

data class UserBackupRestoreReport(
    val restoredFiles: List<String>,
    val skippedFiles: List<String>,
)

data class ApkInspectionSummary(
    val apkSizeBytes: Long,
    val entryCount: Int,
    val detectedRegion: String,
    val baseKind: String,
    val currentServerUrl: String,
    val serverRsaMatches: Boolean?,
    val allArm64Libs16KbReady: Boolean,
    val thirdPartyTelemetryCount: Int,
    val eosPatchStatus: String,
    val hasEmbeddedServer: Boolean,
    val hasIncompatibleLibraries: Boolean,
)

data class ApkPatchSummary(
    val outputApk: String,
    val outputSizeBytes: Long,
    val aligned: Boolean,
    val output16KbReady: Boolean,
    val bridgeInjectionMode: String,
    val redirectedTelemetryUrls: Int,
    val elapsedMs: Double,
)

data class AndroidApkPatchRequest(
    val sourceApk: String,
    val outputApk: String,
    val workspaceRoot: String,
    val newServerUrl: String,
    val serverPublicKeyPem: String?,
    val replaceRsaKey: Boolean,
    val redirectTelemetryToServer: Boolean,
    val injectRustBridge: Boolean,
    val bridgeLibSo: String?,
    val unpackLibSo: String?,
    val mainShimSo: String?,
    val injectBillingOverlay: Boolean,
    val billingOverlayDex: String?,
    val stripEmbeddedServer: Boolean = true,
    val stripIncompatibleLibraries: Boolean = true,
    val applyStockDelta: Boolean = true,
)

data class ClientControlIdentity(
    val publicKey: String,
    val fingerprint: String,
    val createdAt: String,
)

data class ParsedPairingInfo(
    val label: String,
    val host: String,
    val port: Int,
    val serverPubkey: String,
    val serverFingerprint: String,
)

data class RemoteControlResponse(
    val ok: Boolean,
    val method: String,
    val data: JSONObject? = null,
    val error: String? = null,
)

data class DiscoveredLanHost(
    val ip: String,
    val groupName: String,
    val httpPort: Int,
    val controlRpcPort: Int?,
    val regionMode: String,
)

data class PendingPairOffer(
    val peerIp: String,
    val serverLabel: String,
    val serverPubkey: String,
    val serverFingerprint: String,
    val serverHost: String,
    val controlPort: Int,
    val scope: String,
    val sasCode: String,
)

data class LanPairListenerStatus(
    val listening: Boolean = false,
    val deviceName: String = "",
    val tcpPort: Int = 0,
    val secondsRemaining: Long = 0,
    val pendingOffer: PendingPairOffer? = null,
    val acceptedPairingBlob: String? = null,
    val lastError: String? = null,
)

object NativeBridge {
    @Volatile
    var loadError: String? = null
        private set

    init {
        try {
            System.loadLibrary("idolfestive_server_jni")
        } catch (t: Throwable) {
            loadError = t.message ?: t.toString()
        }
    }

    val isLoaded: Boolean
        get() = loadError == null

    // Raw JNI entry points exported by crates/idolfestive-android-jni
    @JvmStatic
    external fun startServer(requestJson: String): String

    @JvmStatic
    external fun stopServer(): String

    @JvmStatic
    external fun getServerStatus(): String

    @JvmStatic
    external fun probeExternalServer(port: Int): String

    @JvmStatic
    external fun fetchRemotePublicKey(baseUrl: String): String

    @JvmStatic
    external fun startImportReceiver(requestJson: String): String

    @JvmStatic
    external fun stopImportReceiver(): String

    @JvmStatic
    external fun getImportReceiverStatus(): String

    @JvmStatic
    external fun createUserBackup(
        workspaceRoot: String,
        outputZip: String,
        includeRsaKeys: Boolean,
    ): String

    @JvmStatic
    external fun restoreUserBackup(
        workspaceRoot: String,
        archivePath: String,
        restoreRsaKeys: Boolean,
    ): String

    @JvmStatic
    external fun setWebAdminPassword(
        workspaceRoot: String,
        username: String,
        password: String,
    ): String

    @JvmStatic
    external fun generateRsaKeys(workspaceRoot: String, keyBits: Int): String

    @JvmStatic
    external fun inspectApk(
        apkPath: String,
        workspaceRoot: String,
        publicKeyPem: String,
    ): String

    @JvmStatic
    external fun patchApkUnsignedAligned(paramsJson: String): String

    @JvmStatic
    external fun getOrCreateClientIdentity(workspaceRoot: String): String

    @JvmStatic
    external fun parsePairingBlob(pairingBlob: String): String

    @JvmStatic
    external fun remoteControlCall(
        workspaceRoot: String,
        pairingBlob: String,
        hostOverride: String,
        portOverride: Int,
        requestJson: String,
    ): String

    @JvmStatic
    external fun discoverLanHosts(timeoutMs: Int, extraBroadcastsCsv: String): String

    @JvmStatic
    external fun startLanPairListener(
        workspaceRoot: String,
        deviceName: String,
        extraBroadcastsCsv: String,
    ): String

    @JvmStatic
    external fun stopLanPairListener(): String

    @JvmStatic
    external fun getLanPairStatus(): String

    @JvmStatic
    external fun respondLanPair(accept: Boolean): String

    @JvmStatic
    external fun localControlCall(
        workspaceRoot: String,
        requestJson: String,
    ): String

    private inline fun <T> parseEnvelope(raw: String, mapper: (JSONObject) -> T): NativeResult<T> {
        return try {
            val obj = JSONObject(raw)
            val ok = obj.optBoolean("ok", false)
            if (ok) {
                val dataObj = obj.optJSONObject("data")
                if (dataObj != null) {
                    NativeResult(ok = true, data = mapper(dataObj))
                } else {
                    NativeResult(ok = true, data = null)
                }
            } else {
                NativeResult(ok = false, error = obj.optString("error", "Unknown native error"))
            }
        } catch (e: Throwable) {
            NativeResult(ok = false, error = "Invalid native JSON response: ${e.message}")
        }
    }

    private fun parseServerStatus(d: JSONObject): EmbeddedServerStatus = EmbeddedServerStatus(
        state = d.optString("state", "stopped"),
        runtime = d.optString("runtime", "android-apk"),
        workspaceRoot = d.optString("workspace_root", ""),
        bindAddress = d.optString("bind_address", "127.0.0.1:8080"),
        regionMode = d.optString("region_mode", "en"),
        startedAtUnix = if (d.isNull("started_at_unix")) null else d.optLong("started_at_unix"),
        rssMib = if (d.isNull("rss_mib")) null else d.optDouble("rss_mib"),
        lastError = if (d.isNull("last_error")) null else d.optString("last_error"),
    )

    private fun parseExternalProbe(d: JSONObject): ExternalServerProbe = ExternalServerProbe(
        detected = d.optBoolean("detected", false),
        baseUrl = d.optString("base_url", "http://127.0.0.1:8080"),
        runtime = if (d.isNull("runtime")) null else d.optString("runtime"),
        version = if (d.isNull("version")) null else d.optString("version"),
        regionMode = if (d.isNull("region_mode")) null else d.optString("region_mode"),
        bind = if (d.isNull("bind")) null else d.optString("bind"),
        rsaXmlSha1 = if (d.isNull("rsa_xml_sha1")) null else d.optString("rsa_xml_sha1"),
        pid = if (d.isNull("pid")) null else d.optInt("pid"),
        uptimeSecs = if (d.isNull("uptime_secs")) null else d.optLong("uptime_secs"),
    )

    private fun parseImportStatus(d: JSONObject): ImportReceiverStatus = ImportReceiverStatus(
        running = d.optBoolean("running", false),
        bindAddress = d.optString("bind_address", ""),
        pin = if (d.isNull("pin")) null else d.optString("pin"),
        allowLan = d.optBoolean("allow_lan", false),
        filesReceived = d.optLong("files_received", 0),
        bytesReceived = d.optLong("bytes_received", 0),
        lastFile = if (d.isNull("last_file")) null else d.optString("last_file"),
    )

    private fun jsonStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return List(arr.length()) { idx -> arr.optString(idx) }
    }

    fun startServerSafe(
        workspaceRoot: String,
        bindAddress: String,
        regionMode: String,
    ): NativeResult<EmbeddedServerStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        val req = JSONObject().apply {
            put("workspace_root", workspaceRoot)
            put("bind_address", bindAddress)
            put("region_mode", regionMode)
            put("data_mode", "real")
        }
        return parseEnvelope(startServer(req.toString()), ::parseServerStatus)
    }

    fun stopServerSafe(): NativeResult<EmbeddedServerStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(stopServer(), ::parseServerStatus)
    }

    fun getServerStatusSafe(): NativeResult<EmbeddedServerStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(getServerStatus(), ::parseServerStatus)
    }

    fun probeExternalServerSafe(port: Int): NativeResult<ExternalServerProbe> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(probeExternalServer(port), ::parseExternalProbe)
    }

    fun fetchRemotePublicKeySafe(baseUrl: String): NativeResult<RemotePublicKey> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(fetchRemotePublicKey(baseUrl)) { d ->
            RemotePublicKey(
                sha1 = d.optString("sha1", ""),
                pem = d.optString("pem", ""),
            )
        }
    }

    fun startImportReceiverSafe(
        workspaceRoot: String,
        port: Int = 18089,
        allowLan: Boolean = false,
    ): NativeResult<ImportReceiverStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        val req = JSONObject().apply {
            put("workspace_root", workspaceRoot)
            put("port", port)
            put("allow_lan", allowLan)
        }
        return parseEnvelope(startImportReceiver(req.toString()), ::parseImportStatus)
    }

    fun stopImportReceiverSafe(): NativeResult<ImportReceiverStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(stopImportReceiver(), ::parseImportStatus)
    }

    fun getImportReceiverStatusSafe(): NativeResult<ImportReceiverStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(getImportReceiverStatus(), ::parseImportStatus)
    }

    fun setWebAdminPasswordSafe(
        workspaceRoot: String,
        username: String,
        password: String,
    ): NativeResult<Boolean> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        val raw = setWebAdminPassword(workspaceRoot, username, password)
        return try {
            val obj = JSONObject(raw)
            if (obj.optBoolean("ok", false)) {
                NativeResult(true, data = true)
            } else {
                NativeResult(false, error = obj.optString("error", "Failed setting password"))
            }
        } catch (e: Throwable) {
            NativeResult(false, error = e.message)
        }
    }

    fun generateRsaKeysSafe(workspaceRoot: String, keyBits: Int = 1024): NativeResult<String> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(generateRsaKeys(workspaceRoot, keyBits)) { d ->
            d.optString("public_key_xml_sha1", "Generated")
        }
    }

    fun createUserBackupSafe(
        workspaceRoot: String,
        outputZip: String,
        includeRsaKeys: Boolean,
    ): NativeResult<UserBackupCreateReport> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(createUserBackup(workspaceRoot, outputZip, includeRsaKeys)) { d ->
            UserBackupCreateReport(
                archivePath = d.optString("archive_path", outputZip),
                archiveSizeBytes = d.optLong("archive_size_bytes", 0),
                filesIncluded = jsonStringList(d.optJSONArray("files_included")),
                excludesCopyrightedAssets = d.optBoolean("excludes_copyrighted_assets", true),
            )
        }
    }

    fun restoreUserBackupSafe(
        workspaceRoot: String,
        archivePath: String,
        restoreRsaKeys: Boolean,
    ): NativeResult<UserBackupRestoreReport> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(restoreUserBackup(workspaceRoot, archivePath, restoreRsaKeys)) { d ->
            UserBackupRestoreReport(
                restoredFiles = jsonStringList(d.optJSONArray("restored_files")),
                skippedFiles = jsonStringList(d.optJSONArray("skipped_files")),
            )
        }
    }

    fun inspectApkSafe(
        apkPath: String,
        workspaceRoot: String,
        publicKeyPem: String?,
    ): NativeResult<ApkInspectionSummary> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(inspectApk(apkPath, workspaceRoot, publicKeyPem ?: "")) { d ->
            val structure = d.optJSONObject("structure")
            val audit = d.optJSONObject("security_audit")
            ApkInspectionSummary(
                apkSizeBytes = d.optLong("apk_size_bytes", 0),
                entryCount = d.optInt("entry_count", 0),
                detectedRegion = d.optString("detected_region", "unknown"),
                baseKind = structure?.optString("base_kind", "unknown") ?: "unknown",
                currentServerUrl = d.optString("current_server_url", ""),
                serverRsaMatches = if (d.isNull("server_rsa_matches")) null else d.optBoolean("server_rsa_matches"),
                allArm64Libs16KbReady = structure?.optBoolean("all_arm64_libs_16kb_ready", false) ?: false,
                thirdPartyTelemetryCount = audit?.optInt("third_party_telemetry_count", 0) ?: 0,
                eosPatchStatus = structure?.optString("eos_crash_patch_status", "unknown") ?: "unknown",
                hasEmbeddedServer = d.optBoolean("has_embedded_server_zip"),
                hasIncompatibleLibraries = structure?.optBoolean("has_armeabi_v7a") == true ||
                    (structure?.optJSONArray("firebase_cpp_libs")?.length() ?: 0) > 0,
            )
        }
    }

    fun patchApkUnsignedAlignedSafe(req: AndroidApkPatchRequest): NativeResult<ApkPatchSummary> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        val json = JSONObject().apply {
            put("source_apk", req.sourceApk)
            put("output_apk", req.outputApk)
            put("workspace_root", req.workspaceRoot)
            put("new_server_url", req.newServerUrl)
            if (!req.serverPublicKeyPem.isNullOrBlank()) {
                put("server_public_key_pem", req.serverPublicKeyPem)
            }
            put("replace_rsa_key", req.replaceRsaKey)
            put("strip_embedded_server_zip", req.stripEmbeddedServer || req.injectRustBridge)
            put("strip_stock_incompatible_libs", req.stripIncompatibleLibraries)
            put("apply_stock_delta", req.applyStockDelta)
            put("redirect_telemetry_to_server", req.redirectTelemetryToServer)
            put("inject_rust_bridge", req.injectRustBridge)
            if (!req.bridgeLibSo.isNullOrBlank()) put("bridge_lib_so", req.bridgeLibSo)
            if (!req.unpackLibSo.isNullOrBlank()) put("unpack_lib_so", req.unpackLibSo)
            if (!req.mainShimSo.isNullOrBlank()) put("main_shim_so", req.mainShimSo)
            put("inject_billing_overlay", req.injectBillingOverlay)
            if (!req.billingOverlayDex.isNullOrBlank()) put("billing_overlay_dex", req.billingOverlayDex)
        }
        return parseEnvelope(patchApkUnsignedAligned(json.toString())) { d ->
            ApkPatchSummary(
                outputApk = d.optString("output_apk", req.outputApk),
                outputSizeBytes = d.optLong("output_size_bytes", 0),
                aligned = d.optBoolean("aligned", false),
                output16KbReady = d.optBoolean("output_16kb_ready", false),
                bridgeInjectionMode = d.optString("bridge_injection_mode", ""),
                redirectedTelemetryUrls = d.optInt("redirected_telemetry_urls", 0),
                elapsedMs = d.optDouble("elapsed_ms", 0.0),
            )
        }
    }

    fun getOrCreateClientIdentitySafe(workspaceRoot: String): NativeResult<ClientControlIdentity> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(getOrCreateClientIdentity(workspaceRoot)) { d ->
            ClientControlIdentity(
                publicKey = d.optString("public_key", ""),
                fingerprint = d.optString("fingerprint", ""),
                createdAt = d.optString("created_at", ""),
            )
        }
    }

    fun parsePairingBlobSafe(pairingBlob: String): NativeResult<ParsedPairingInfo> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(parsePairingBlob(pairingBlob)) { d ->
            ParsedPairingInfo(
                label = d.optString("label", ""),
                host = d.optString("host", ""),
                port = d.optInt("port", 8081),
                serverPubkey = d.optString("server_pubkey", ""),
                serverFingerprint = d.optString("server_fingerprint", ""),
            )
        }
    }

    fun remoteControlCallSafe(
        workspaceRoot: String,
        pairingBlob: String,
        requestJson: JSONObject,
        hostOverride: String = "",
        portOverride: Int = 0,
    ): NativeResult<RemoteControlResponse> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(
            remoteControlCall(
                workspaceRoot,
                pairingBlob,
                hostOverride.trim(),
                portOverride,
                requestJson.toString(),
            )
        ) { d ->
            RemoteControlResponse(
                ok = d.optBoolean("ok", false),
                method = d.optString("method", ""),
                data = d.optJSONObject("data"),
                error = if (d.isNull("error")) null else d.optString("error").takeIf { it.isNotEmpty() },
            )
        }
    }

    fun localLanBroadcastsCsv(): String {
        val addrs = LinkedHashSet<String>()
        try {
            val ifaces = java.net.NetworkInterface.getNetworkInterfaces()
            while (ifaces != null && ifaces.hasMoreElements()) {
                val iface = ifaces.nextElement()
                if (!iface.isUp || iface.isLoopback) continue
                for (ia in iface.interfaceAddresses) {
                    val bcast = ia.broadcast
                    if (bcast is java.net.Inet4Address) {
                        val ip = bcast.hostAddress
                        if (!ip.isNullOrBlank() && ip != "0.0.0.0") {
                            addrs.add(ip)
                        }
                    }
                }
            }
        } catch (_: Throwable) {
        }
        return addrs.joinToString(",")
    }

    fun discoverLanHostsSafe(
        timeoutMs: Int = 1500,
        extraBroadcastsCsv: String = localLanBroadcastsCsv(),
    ): NativeResult<List<DiscoveredLanHost>> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(discoverLanHosts(timeoutMs, extraBroadcastsCsv)) { d ->
            val arr = d.optJSONArray("hosts")
            val out = mutableListOf<DiscoveredLanHost>()
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val o = arr.getJSONObject(i)
                    val ctrlPort = if (o.isNull("control_rpc_port")) null else o.optInt("control_rpc_port").takeIf { it > 0 }
                    out.add(
                        DiscoveredLanHost(
                            ip = o.optString("ip", ""),
                            groupName = o.optString("group_name", "IdolFestive"),
                            httpPort = o.optInt("http_port", 8080),
                            controlRpcPort = ctrlPort,
                            regionMode = o.optString("region_mode", "all"),
                        )
                    )
                }
            }
            out
        }
    }

    private fun parseLanPairStatusObj(d: JSONObject): LanPairListenerStatus {
        val offerObj = d.optJSONObject("pending_offer")
        val offer = if (offerObj != null) {
            PendingPairOffer(
                peerIp = offerObj.optString("peer_ip", ""),
                serverLabel = offerObj.optString("server_label", ""),
                serverPubkey = offerObj.optString("server_pubkey", ""),
                serverFingerprint = offerObj.optString("server_fingerprint", ""),
                serverHost = offerObj.optString("server_host", ""),
                controlPort = offerObj.optInt("control_port", 8081),
                scope = offerObj.optString("scope", "admin"),
                sasCode = offerObj.optString("sas_code", ""),
            )
        } else {
            null
        }
        return LanPairListenerStatus(
            listening = d.optBoolean("listening", false),
            deviceName = d.optString("device_name", ""),
            tcpPort = d.optInt("tcp_port", 0),
            secondsRemaining = d.optLong("seconds_remaining", 0),
            pendingOffer = offer,
            acceptedPairingBlob = if (d.isNull("accepted_pairing_blob")) null else d.optString("accepted_pairing_blob").takeIf { it.isNotEmpty() },
            lastError = if (d.isNull("last_error")) null else d.optString("last_error").takeIf { it.isNotEmpty() },
        )
    }

    fun startLanPairListenerSafe(
        workspaceRoot: String,
        deviceName: String,
        extraBroadcastsCsv: String = localLanBroadcastsCsv(),
    ): NativeResult<LanPairListenerStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(
            startLanPairListener(workspaceRoot, deviceName, extraBroadcastsCsv),
            ::parseLanPairStatusObj,
        )
    }

    fun stopLanPairListenerSafe(): NativeResult<LanPairListenerStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(stopLanPairListener(), ::parseLanPairStatusObj)
    }

    fun getLanPairStatusSafe(): NativeResult<LanPairListenerStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(getLanPairStatus(), ::parseLanPairStatusObj)
    }

    fun respondLanPairSafe(accept: Boolean): NativeResult<LanPairListenerStatus> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(respondLanPair(accept), ::parseLanPairStatusObj)
    }

    fun localControlCallSafe(
        workspaceRoot: String,
        requestJson: JSONObject,
    ): NativeResult<RemoteControlResponse> {
        if (!isLoaded) return NativeResult(false, error = "Native library not loaded: $loadError")
        return parseEnvelope(
            localControlCall(workspaceRoot, requestJson.toString())
        ) { d ->
            RemoteControlResponse(
                ok = d.optBoolean("ok", false),
                method = d.optString("method", ""),
                data = d.optJSONObject("data"),
                error = if (d.isNull("error")) null else d.optString("error").takeIf { it.isNotEmpty() },
            )
        }
    }
}
