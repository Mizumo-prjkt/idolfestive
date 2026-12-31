package io.idolfestive.server.ui.screens

import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import io.idolfestive.server.AndroidApkPatchRequest
import io.idolfestive.server.ApkInspectionSummary
import io.idolfestive.server.ApkPatchSummary
import io.idolfestive.server.NativeBridge
import io.idolfestive.server.apk.ApkSignResult
import io.idolfestive.server.apk.ApksigSigner
import io.idolfestive.server.apk.ExtractedPayloads
import io.idolfestive.server.apk.PayloadExtractor
import io.idolfestive.server.apk.ShizukuHelper
import io.idolfestive.server.apk.ShizukuStatus
import io.idolfestive.server.data.AppMode
import io.idolfestive.server.data.AppPreferences
import io.idolfestive.server.data.AppSettingsState
import io.idolfestive.server.data.SafAssetImporter
import io.idolfestive.server.service.IdolFestiveForegroundService
import io.idolfestive.server.ui.components.ExpressiveActionWrap
import io.idolfestive.server.ui.components.ExpressiveCardHeader
import io.idolfestive.server.ui.components.ExpressiveHeroCard
import io.idolfestive.server.ui.components.ExpressiveSectionCard
import io.idolfestive.server.ui.components.ExpressiveStatusPill
import io.idolfestive.server.ui.components.ExpressiveToggleRow
import io.idolfestive.server.ui.theme.LocalIdolFestiveMetrics
import io.idolfestive.server.ui.theme.LocalIdolFestiveSemanticColors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

@Composable
fun ApkPatcherScreen(
    settings: AppSettingsState,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val prefs = remember { AppPreferences(context) }
    val scope = rememberCoroutineScope()
    val runtimeState by IdolFestiveForegroundService.runtimeState.collectAsState()
    val semantic = LocalIdolFestiveSemanticColors.current
    val metrics = LocalIdolFestiveMetrics.current
    val heroTitleStyle = if (metrics.isCompactWidth) MaterialTheme.typography.titleLarge else MaterialTheme.typography.headlineSmall

    val defaultPort = remember(settings.bindAddress) { prefs.configuredPort(settings) }
    val clientMode = settings.appMode == AppMode.Client
    val pairedHost = remember(settings.remotePairingBlob, settings.remoteHostOverride) {
        settings.remoteHostOverride.trim().ifBlank {
            settings.remotePairingBlob.takeIf { it.isNotBlank() }?.let {
                NativeBridge.parsePairingBlobSafe(it).data?.host
            }.orEmpty()
        }
    }
    var serverUrl by remember(clientMode, pairedHost, defaultPort) {
        mutableStateOf(if (clientMode) "" else "http://127.0.0.1:$defaultPort")
    }
    var pairedKey by remember(settings.remotePairingBlob, pairedHost) { mutableStateOf<File?>(null) }
    var payloads by remember { mutableStateOf<ExtractedPayloads?>(null) }

    var sourceApkFile by remember { mutableStateOf<File?>(null) }
    var sourceApkDisplayName by remember { mutableStateOf<String?>(null) }
    var inspection by remember { mutableStateOf<ApkInspectionSummary?>(null) }

    var redirectTelemetry by remember { mutableStateOf(true) }
    var injectRustBridge by remember { mutableStateOf(true) }
    var injectBillingOverlay by remember { mutableStateOf(true) }
    var replaceRsaKey by remember { mutableStateOf(true) }
    var advanced by remember { mutableStateOf(false) }
    var stripEmbedded by remember { mutableStateOf(true) }
    var stripLibraries by remember { mutableStateOf(true) }
    var stockDelta by remember { mutableStateOf(true) }

    var busy by remember { mutableStateOf(false) }
    var busyLabel by remember { mutableStateOf("") }
    var keyStatus by remember { mutableStateOf<String?>(null) }
    var errorMessage by remember { mutableStateOf<String?>(null) }

    var patchSummary by remember { mutableStateOf<ApkPatchSummary?>(null) }
    var signResult by remember { mutableStateOf<ApkSignResult?>(null) }
    var saveCopyMessage by remember { mutableStateOf<String?>(null) }
    var shizukuStatus by remember { mutableStateOf(ShizukuHelper.checkStatus(context)) }
    var shizukuBusy by remember { mutableStateOf(false) }

    LaunchedEffect(Unit) {
        val extracted = withContext(Dispatchers.IO) {
            PayloadExtractor.ensureExtracted(context, prefs.workspaceDir)
        }
        payloads = extracted
        injectRustBridge = extracted.bridgeReady
        injectBillingOverlay = extracted.billingReady
        if (!clientMode && runtimeState.companionModeActive) {
            serverUrl = runtimeState.externalProbe.baseUrl
        }
    }

    fun activePublicKeyFile(): File? {
        if (clientMode) return pairedKey
        val companion = File(prefs.workspaceDir, "companion_publickey.pem")
        val preferRemote = settings.appMode == AppMode.Client || runtimeState.companionModeActive
        if (preferRemote && companion.isFile) {
            return companion
        }
        return File(prefs.workspaceDir, "publickey.pem").takeIf { it.isFile }
            ?: companion.takeIf { it.isFile }
    }

    val pickSourceApkLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            busy = true
            busyLabel = "Staging and inspecting APK..."
            sourceApkFile = null
            inspection = null
            errorMessage = null
            patchSummary = null
            signResult = null
            saveCopyMessage = null

            val (docName, _) = withContext(Dispatchers.IO) {
                SafAssetImporter.queryDocumentMeta(context, uri)
            }
            val stagedFile = File(context.cacheDir, "source_llas.apk")
            val copyErr = withContext(Dispatchers.IO) {
                runCatching {
                    context.contentResolver.openInputStream(uri)?.use { inp ->
                        stagedFile.outputStream().use { out -> inp.copyTo(out, bufferSize = 128 * 1024) }
                    } ?: error("Could not read selected APK")
                }.exceptionOrNull()
            }
            if (copyErr != null) {
                errorMessage = "Failed staging source APK: ${copyErr.message}"
                busy = false
                busyLabel = ""
                return@launch
            }

            if (!clientMode && runtimeState.companionModeActive && activePublicKeyFile() == null) {
                withContext(Dispatchers.IO) {
                    val fetched = NativeBridge.fetchRemotePublicKeySafe(runtimeState.externalProbe.baseUrl)
                    if (fetched.ok && fetched.data != null) {
                        File(prefs.workspaceDir, "companion_publickey.pem")
                            .writeText(fetched.data.pem, Charsets.UTF_8)
                    }
                }
            }

            val inspectRes = withContext(Dispatchers.IO) {
                NativeBridge.inspectApkSafe(
                    apkPath = stagedFile.absolutePath,
                    workspaceRoot = prefs.workspaceDir.absolutePath,
                    publicKeyPem = activePublicKeyFile()?.absolutePath,
                )
            }
            sourceApkFile = stagedFile
            sourceApkDisplayName = docName ?: stagedFile.name
            if (inspectRes.ok && inspectRes.data != null) {
                inspection = inspectRes.data
                stripEmbedded = inspectRes.data.hasEmbeddedServer
                stripLibraries = inspectRes.data.hasIncompatibleLibraries
                stockDelta = inspectRes.data.eosPatchStatus == "stock_delta_ready"
            } else {
                inspection = null
                errorMessage = inspectRes.error ?: "APK inspection failed."
            }
            busy = false
            busyLabel = ""
        }
    }

    val saveSignedApkLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("application/vnd.android.package-archive")
    ) { uri ->
        val signedFile = signResult?.signedApk ?: return@rememberLauncherForActivityResult
        if (uri == null || !signedFile.isFile) return@rememberLauncherForActivityResult
        scope.launch(Dispatchers.IO) {
            val res = runCatching {
                context.contentResolver.openOutputStream(uri)?.use { out ->
                    signedFile.inputStream().use { inp -> inp.copyTo(out, bufferSize = 128 * 1024) }
                } ?: error("Could not open destination URI")
            }
            saveCopyMessage = if (res.isSuccess) {
                "Saved patched APK copy for Shizuku or ADB install."
            } else {
                "Save failed: ${res.exceptionOrNull()?.message}"
            }
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = metrics.screenPaddingH, vertical = metrics.screenPaddingV),
        verticalArrangement = Arrangement.spacedBy(metrics.sectionSpacing),
    ) {
        if (busy) {
            ExpressiveSectionCard(
                containerColor = MaterialTheme.colorScheme.secondaryContainer,
                contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
            ) {
                Text(busyLabel, style = MaterialTheme.typography.titleSmall)
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }
        }

        if (errorMessage != null) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.errorContainer,
                contentColor = MaterialTheme.colorScheme.onErrorContainer,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = errorMessage!!,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(14.dp),
                )
            }
        }

        // 1. Hero Card: Source APK Picker & Bundled Capabilities
        ExpressiveHeroCard {
            ExpressiveCardHeader(
                title = "On-Device SIFAS Patcher",
                titleStyle = heroTitleStyle,
            ) {
                ExpressiveStatusPill(
                    text = if (shizukuStatus == ShizukuStatus.Ready) "Shizuku Ready" else "16 KB Align",
                    containerColor = if (shizukuStatus == ShizukuStatus.Ready) {
                        semantic.okContainer
                    } else {
                        MaterialTheme.colorScheme.surfaceContainerLow
                    },
                    contentColor = if (shizukuStatus == ShizukuStatus.Ready) {
                        semantic.onOkContainer
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                )
            }
            Text(
                text = "Obtain the Love Live! School Idol Festival ALL STARS base APK from APKPure yourself (no download links provided). Pick it below to patch, 16 KB align, and sign with Google apksig locally.",
                style = MaterialTheme.typography.bodySmall,
            )

            ExpressiveActionWrap {
                ExpressiveStatusPill(
                    text = "Pure-Rust 16 KB",
                    containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                )
                ExpressiveStatusPill(
                    text = "Apksig v1/v2/v3",
                    containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                )
                if (payloads?.bridgeReady == true) {
                    ExpressiveStatusPill(
                        text = "ARM64 Bridge",
                        containerColor = semantic.okContainer,
                        contentColor = semantic.onOkContainer,
                    )
                }
                if (payloads?.billingReady == true) {
                    ExpressiveStatusPill(
                        text = "Billing DEX",
                        containerColor = semantic.okContainer,
                        contentColor = semantic.onOkContainer,
                    )
                }
            }

            Button(
                onClick = {
                    pickSourceApkLauncher.launch(
                        arrayOf("application/vnd.android.package-archive", "application/octet-stream")
                    )
                },
                enabled = !busy,
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.primary,
                    contentColor = MaterialTheme.colorScheme.onPrimary,
                ),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = if (sourceApkDisplayName == null) "Pick Stock SIFAS APK" else "Change APK ($sourceApkDisplayName)",
                    maxLines = 1,
                )
            }

            if (inspection != null) {
                val rep = inspection!!
                Surface(
                    shape = MaterialTheme.shapes.small,
                    color = MaterialTheme.colorScheme.surface,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = "Base: ${rep.baseKind} | Region: ${rep.detectedRegion} | Size: ${String.format("%.1f", rep.apkSizeBytes / (1024.0 * 1024.0))} MiB\nCurrent URL: ${rep.currentServerUrl.ifBlank { "not found" }}\n16 KB libs: ${if (rep.allArm64Libs16KbReady) "ready" else "will align"} | EOS patch: ${rep.eosPatchStatus} | Telemetry URLs: ${rep.thirdPartyTelemetryCount}",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            }
        }

        // 2. Server RSA Public Key Source
        ExpressiveSectionCard {
            val hasLocalKey = File(prefs.workspaceDir, "publickey.pem").isFile
            val hasRemoteKey = File(prefs.workspaceDir, "companion_publickey.pem").isFile
            Text("Server RSA Public Key", style = MaterialTheme.typography.titleMedium)
            Text(
                text = when {
                    clientMode && pairedKey != null -> "Using the paired desktop server key."
                    clientMode -> "Load the paired PC key and game server address before patching."
                    runtimeState.companionModeActive && hasRemoteKey ->
                        "Using pulled Termux publickey.pem."
                    hasLocalKey ->
                        "Using Standalone internal workspace publickey.pem."
                    else ->
                        "No RSA public key found yet. Generate a local Standalone keypair or pull from your paired Desktop Server."
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )

            ExpressiveActionWrap {
                if (clientMode && settings.remotePairingBlob.isNotBlank()) {
                    FilledTonalButton(
                        onClick = {
                            scope.launch {
                                busy = true
                                busyLabel = "Loading paired PC settings..."
                                pairedKey = null
                                val result = withContext(Dispatchers.IO) {
                                    runCatching {
                                        fun fetch(method: String): JSONObject {
                                            val res = NativeBridge.remoteControlCallSafe(
                                                prefs.workspaceDir.absolutePath, settings.remotePairingBlob,
                                                JSONObject().put("method", method), settings.remoteHostOverride, settings.remotePortOverride,
                                            )
                                            return res.data?.data ?: error(res.error ?: res.data?.error ?: "No response from PC")
                                        }
                                        val port = fetch("get_status").getString("bind_address").substringAfterLast(':').toInt()
                                        require(port in 1..65535 && pairedHost.isNotBlank()) { "Invalid game server address" }
                                        val host = if (':' in pairedHost) "[${pairedHost.trim('[', ']')}]" else pairedHost
                                        val pem = fetch("get_public_key").getString("pem")
                                        require(pem.isNotBlank()) { "Missing server key" }
                                        val key = File(prefs.workspaceDir, "paired_pc_publickey.pem")
                                        key.writeText(pem)
                                        key to "http://$host:$port"
                                    }
                                }
                                keyStatus = result.fold({ (file, url) ->
                                    pairedKey = file
                                    serverUrl = url
                                    "Loaded the desktop key and $url."
                                }, { "Could not load PC settings: ${it.message}" })
                                busy = false
                                busyLabel = ""
                            }
                        },
                        enabled = !busy,
                    ) {
                        Text("Use paired PC")
                    }
                }
                if (runtimeState.companionModeActive) {
                    FilledTonalButton(
                        onClick = {
                            scope.launch(Dispatchers.IO) {
                                val res = NativeBridge.fetchRemotePublicKeySafe(runtimeState.externalProbe.baseUrl)
                                keyStatus = if (res.ok && res.data != null) {
                                    File(prefs.workspaceDir, "companion_publickey.pem")
                                        .writeText(res.data.pem, Charsets.UTF_8)
                                    "Fetched Termux publickey.pem (SHA-1: ${res.data.sha1})."
                                } else {
                                    "Failed fetching Termux key: ${res.error}"
                                }
                            }
                        },
                        enabled = !busy,
                    ) {
                        Text("Fetch Termux Key", maxLines = 1)
                    }
                }
                OutlinedButton(
                    onClick = {
                        scope.launch(Dispatchers.IO) {
                            val res = NativeBridge.generateRsaKeysSafe(prefs.workspaceDir.absolutePath, 1024)
                            keyStatus = if (res.ok) {
                                "Generated local RSA keypair (SHA-1: ${res.data})."
                            } else {
                                "Key generation failed: ${res.error}"
                            }
                        }
                    },
                    enabled = !busy,
                ) {
                    Text(if (hasLocalKey) "Rotate Local Key" else "Generate Local Key", maxLines = 1)
                }
            }
            if (keyStatus != null) {
                Text(
                    text = keyStatus!!,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        }

        // 3. Target URL & Patch Options
        ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
            Text("Target Server & Patches", style = MaterialTheme.typography.titleMedium)
            OutlinedTextField(
                value = serverUrl,
                onValueChange = { serverUrl = it },
                label = { Text("Target server URL(s)") },
                supportingText = { Text("Comma-separated fallback URLs supported (e.g. http://127.0.0.1:8080).") },
                singleLine = true,
                shape = MaterialTheme.shapes.small,
                modifier = Modifier.fillMaxWidth(),
            )
            ExpressiveToggleRow(
                title = "Redirect telemetry locally",
                subtitle = "Routes Crashlytics and SmartBeat requests to your private server.",
                checked = redirectTelemetry,
                onCheckedChange = { redirectTelemetry = it },
            )
            ExpressiveToggleRow(
                title = "Inject Rust bridge & 16 KB shim",
                subtitle = if (payloads?.bridgeReady == true) {
                    "Embeds libIdolFestive.so for Unity error capture and Android 15/16 compatibility."
                } else {
                    "Bundled ARM64 bridge libraries not present in this APK build."
                },
                checked = injectRustBridge && (payloads?.bridgeReady == true),
                enabled = payloads?.bridgeReady == true,
                onCheckedChange = { injectRustBridge = it },
            )
            if (injectRustBridge && payloads?.bridgeReady == true) {
                ExpressiveToggleRow(
                    title = "Private Exchange billing overlay",
                    subtitle = "Replaces Play Billing popups with local in-game currency dialogs.",
                    checked = injectBillingOverlay && (payloads?.billingReady == true),
                    enabled = payloads?.billingReady == true,
                    onCheckedChange = { injectBillingOverlay = it },
                )
            }
            ExpressiveToggleRow(
                title = "Replace server RSA public key",
                subtitle = "Embeds active server publickey.pem into global-metadata.dat.",
                checked = replaceRsaKey,
                onCheckedChange = { replaceRsaKey = it },
            )
            OutlinedButton(onClick = { advanced = !advanced }) {
                Text(if (advanced) "Hide advanced patches" else "Advanced patches")
            }
            if (advanced) {
                ExpressiveToggleRow(
                    title = "Remove embedded server archive",
                    subtitle = "The Rust bridge requires this option.",
                    checked = stripEmbedded || injectRustBridge,
                    enabled = !busy && !injectRustBridge,
                    onCheckedChange = { stripEmbedded = it },
                )
                ExpressiveToggleRow(
                    title = "Remove incompatible libraries",
                    subtitle = "Remove legacy 32-bit and Firebase libraries from stock builds.",
                    checked = stripLibraries,
                    enabled = !busy,
                    onCheckedChange = { stripLibraries = it },
                )
                ExpressiveToggleRow(
                    title = "Apply stock compatibility patch",
                    subtitle = "Inspection selects this for supported stock builds.",
                    checked = stockDelta,
                    enabled = !busy,
                    onCheckedChange = { stockDelta = it },
                )
            }

            Button(
                onClick = {
                    val src = sourceApkFile ?: return@Button
                    scope.launch {
                        busy = true
                        errorMessage = null
                        patchSummary = null
                        signResult = null
                        saveCopyMessage = null

                        val outDir = File(prefs.workspaceDir, "patched_apks").apply { mkdirs() }
                        val unsignedAligned = File(context.cacheDir, "llas_aligned_unsigned.apk")
                        val signedApk = File(outDir, "LLAS_patched_signed.apk")
                        val keystoreDir = File(prefs.workspaceDir, "keystore")

                        busyLabel = "Patching & 16 KB aligning in Rust..."
                        val p = payloads
                        val patchRes = withContext(Dispatchers.IO) {
                            NativeBridge.patchApkUnsignedAlignedSafe(
                                AndroidApkPatchRequest(
                                    sourceApk = src.absolutePath,
                                    outputApk = unsignedAligned.absolutePath,
                                    workspaceRoot = prefs.workspaceDir.absolutePath,
                                    newServerUrl = serverUrl.trim(),
                                    serverPublicKeyPem = activePublicKeyFile()?.absolutePath,
                                    replaceRsaKey = replaceRsaKey,
                                    stripEmbeddedServer = stripEmbedded,
                                    stripIncompatibleLibraries = stripLibraries,
                                    applyStockDelta = stockDelta,
                                    redirectTelemetryToServer = redirectTelemetry,
                                    injectRustBridge = injectRustBridge && (p?.bridgeReady == true),
                                    bridgeLibSo = p?.bridgeLibSo?.absolutePath,
                                    unpackLibSo = p?.unpackLibSo?.absolutePath,
                                    mainShimSo = p?.mainShimSo?.absolutePath,
                                    injectBillingOverlay = injectRustBridge && p?.bridgeReady == true && injectBillingOverlay && p.billingReady,
                                    billingOverlayDex = p?.billingOverlayDex?.absolutePath,
                                )
                            )
                        }

                        if (!patchRes.ok || patchRes.data == null) {
                            errorMessage = patchRes.error ?: "APK patching failed."
                            busy = false
                            busyLabel = ""
                            return@launch
                        }
                        patchSummary = patchRes.data

                        busyLabel = "Signing (v1/v2/v3) & verifying via Google apksig..."
                        val signed = withContext(Dispatchers.IO) {
                            runCatching {
                                ApksigSigner.signAndVerify(
                                    inputAlignedApk = unsignedAligned,
                                    outputSignedApk = signedApk,
                                    keystoreDir = keystoreDir,
                                    minSdkVersion = 24,
                                )
                            }
                        }
                        unsignedAligned.delete()

                        if (signed.isSuccess) {
                            val sr = signed.getOrThrow()
                            signResult = sr
                            if (!sr.verified) {
                                errorMessage = "APK signed but verification reported: ${sr.errorSummary}"
                            }
                        } else {
                            errorMessage = "apksig signing failed: ${signed.exceptionOrNull()?.message}"
                        }
                        busy = false
                        busyLabel = ""
                    }
                },
                enabled = !busy && inspection != null && sourceApkFile != null && serverUrl.isNotBlank() &&
                    (!replaceRsaKey || activePublicKeyFile()?.isFile == true),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(if (busy) "Working..." else "Patch, Align (16 KB) & Sign APK", maxLines = 1)
            }
        }

        // 4. Signed Output & Shizuku 1-Tap Install
        if (signResult != null && patchSummary != null) {
            val sr = signResult!!
            val ps = patchSummary!!
            ExpressiveSectionCard(
                containerColor = MaterialTheme.colorScheme.tertiaryContainer,
                contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
            ) {
                Text(
                    text = if (sr.verified) "Patched APK Signed & Verified" else "Patched APK Created",
                    style = MaterialTheme.typography.titleMedium,
                )
                Text(
                    text = "Size: ${String.format("%.1f", sr.signedApk.length() / (1024.0 * 1024.0))} MiB | 16 KB aligned: ${ps.aligned && ps.output16KbReady} | Schemes: v1=${sr.v1Verified}, v2=${sr.v2Verified}, v3=${sr.v3Verified} | Telemetry redirected: ${ps.redirectedTelemetryUrls}",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                )
                if (shizukuStatus == ShizukuStatus.Ready) {
                    Button(
                        onClick = {
                            scope.launch {
                                shizukuBusy = true
                                saveCopyMessage = "Installing via Shizuku..."
                                val res = withContext(Dispatchers.IO) {
                                    ShizukuHelper.installApk(sr.signedApk)
                                }
                                shizukuBusy = false
                                saveCopyMessage = res.output
                            }
                        },
                        enabled = sr.verified && !shizukuBusy,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(if (shizukuBusy) "Installing via Shizuku..." else "1-Tap Install via Shizuku", maxLines = 1)
                    }
                }
                ExpressiveActionWrap {
                    OutlinedButton(
                        enabled = sr.verified && !shizukuBusy,
                        onClick = {
                            val apkUri = FileProvider.getUriForFile(
                                context,
                                "${context.packageName}.fileprovider",
                                sr.signedApk,
                            )
                            val installIntent = Intent(Intent.ACTION_VIEW).apply {
                                setDataAndType(apkUri, "application/vnd.android.package-archive")
                                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                            }
                            runCatching { context.startActivity(installIntent) }
                                .onFailure { errorMessage = "Installer launch failed: ${it.message}" }
                        },
                    ) {
                        Text("Android Installer", maxLines = 1)
                    }
                    OutlinedButton(
                        onClick = { saveSignedApkLauncher.launch("LLAS_patched_signed.apk") },
                    ) {
                        Text("Save Copy...", maxLines = 1)
                    }
                }
                if (saveCopyMessage != null) {
                    Text(saveCopyMessage!!, style = MaterialTheme.typography.bodySmall)
                }
            }
        }
    }
}
