package io.idolfestive.server.ui.screens

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.os.Build
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.Storage
import androidx.compose.material.icons.rounded.Wifi
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import io.idolfestive.server.ClientControlIdentity
import io.idolfestive.server.DiscoveredLanHost
import io.idolfestive.server.LanPairListenerStatus
import io.idolfestive.server.NativeBridge
import io.idolfestive.server.ParsedPairingInfo
import io.idolfestive.server.data.AppMode
import io.idolfestive.server.data.AppPreferences
import io.idolfestive.server.data.AppSettingsState
import io.idolfestive.server.service.IdolFestiveForegroundService
import io.idolfestive.server.ui.components.ExpressiveActionWrap
import io.idolfestive.server.ui.components.ExpressiveBinaryGroup
import io.idolfestive.server.ui.components.ExpressiveCardHeader
import io.idolfestive.server.ui.components.ExpressiveFilterChip
import io.idolfestive.server.ui.components.ExpressiveHeroCard
import io.idolfestive.server.ui.components.ExpressiveModeSwitch
import io.idolfestive.server.ui.components.ExpressivePairedFields
import io.idolfestive.server.ui.components.ExpressiveSectionCard
import io.idolfestive.server.ui.components.ExpressiveStatusPill
import io.idolfestive.server.ui.components.ExpressiveToggleRow
import io.idolfestive.server.ui.theme.LocalIdolFestiveMetrics
import io.idolfestive.server.ui.theme.LocalIdolFestiveSemanticColors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

private const val DEFAULT_PUBLIC_CDN_URL = ""

@Composable
fun HomeScreen(
    settings: AppSettingsState,
    onUpdateSettings: (AppSettingsState) -> Unit,
    onNavigateToTab: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val prefs = remember { AppPreferences(context) }
    val metrics = LocalIdolFestiveMetrics.current

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = metrics.screenPaddingH, vertical = metrics.screenPaddingV),
        verticalArrangement = Arrangement.spacedBy(metrics.sectionSpacing),
    ) {
        ExpressiveModeSwitch(
            selectedMode = settings.appMode,
            onSelectMode = { nextMode ->
                onUpdateSettings(settings.copy(appMode = nextMode))
            },
        )

        when (settings.appMode) {
            AppMode.Standalone -> StandaloneHomeContent(
                prefs = prefs,
                settings = settings,
                onUpdateSettings = onUpdateSettings,
                onNavigateToTab = onNavigateToTab,
            )
            AppMode.Client -> ClientHomeContent(
                prefs = prefs,
                settings = settings,
                onUpdateSettings = onUpdateSettings,
                onNavigateToTab = onNavigateToTab,
            )
        }
    }
}

@Composable
private fun StandaloneHomeContent(
    prefs: AppPreferences,
    settings: AppSettingsState,
    onUpdateSettings: (AppSettingsState) -> Unit,
    onNavigateToTab: (Int) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val runtimeState by IdolFestiveForegroundService.runtimeState.collectAsState()
    val semantic = LocalIdolFestiveSemanticColors.current
    val metrics = LocalIdolFestiveMetrics.current
    val heroTitleStyle = if (metrics.isCompactWidth) MaterialTheme.typography.titleLarge else MaterialTheme.typography.headlineSmall

    var workspace by remember { mutableStateOf(prefs.inspectWorkspaceSummary()) }
    var bindAddress by remember(settings.bindAddress) { mutableStateOf(settings.bindAddress) }
    var regionMode by remember(settings.regionMode) { mutableStateOf(settings.regionMode) }

    var cdnServer by remember { mutableStateOf("idolfestive") }
    var cdnFallbackEnabled by remember { mutableStateOf(false) }
    var customCdnUrl by remember { mutableStateOf(DEFAULT_PUBLIC_CDN_URL) }
    var statusNotice by remember { mutableStateOf<String?>(null) }
    var busyCdn by remember { mutableStateOf(false) }
    var busyKeygen by remember { mutableStateOf(false) }

    fun refreshLocalState() {
        scope.launch(Dispatchers.IO) {
            IdolFestiveForegroundService.refreshProbeAndStatus(context)
            workspace = prefs.inspectWorkspaceSummary()
            val cfgRes = NativeBridge.localControlCallSafe(
                prefs.workspaceDir.absolutePath,
                JSONObject().put("method", "get_server_config"),
            )
            val d = cfgRes.data?.data
            if (cfgRes.ok && cfgRes.data?.ok == true && d != null) {
                val srv = d.optString("cdn_server", "idolfestive")
                cdnServer = srv
                cdnFallbackEnabled = d.optBoolean("cdn_fallback_enabled", false)
                if (!srv.equals("idolfestive", ignoreCase = true) &&
                    !srv.equals("idolfestive_tls", ignoreCase = true) &&
                    srv.isNotBlank()
                ) {
                    customCdnUrl = srv
                } else {
                    val fb = d.optString("cdn_fallback_url", DEFAULT_PUBLIC_CDN_URL)
                    if (fb.isNotBlank()) customCdnUrl = fb
                }
            }
        }
    }

    LaunchedEffect(Unit) {
        refreshLocalState()
    }

    val isLocalCdn = cdnServer.equals("idolfestive", ignoreCase = true) ||
        cdnServer.equals("idolfestive_tls", ignoreCase = true)
    val embedded = runtimeState.embedded
    val isRunning = embedded.state == "running" || embedded.state == "starting"

    fun applyCdnConfig(nextCdn: String, nextPartial: String, nextFallback: Boolean) {
        scope.launch {
            busyCdn = true
            val req = JSONObject().apply {
                put("method", "update_server_config")
                put("cdn_server", nextCdn)
                put("cdn_partial_file_capability", nextPartial)
                put("cdn_fallback_enabled", nextFallback)
                put("cdn_fallback_url", customCdnUrl.trim().ifEmpty { DEFAULT_PUBLIC_CDN_URL })
            }
            val res = withContext(Dispatchers.IO) {
                NativeBridge.localControlCallSafe(prefs.workspaceDir.absolutePath, req)
            }
            busyCdn = false
            if (res.ok && res.data?.ok == true) {
                cdnServer = nextCdn
                cdnFallbackEnabled = nextFallback
                statusNotice = if (nextCdn == "idolfestive") {
                    "Switched asset delivery to Local Offline Archive."
                } else {
                    "Switched asset delivery to CDN provider: $nextCdn"
                }
            } else {
                statusNotice = "CDN update failed: ${res.error ?: res.data?.error ?: "unknown"}"
            }
        }
    }

    // Companion mode alert if Termux is already hosting on this port
    if (runtimeState.companionModeActive) {
        ExpressiveSectionCard(
            containerColor = MaterialTheme.colorScheme.tertiaryContainer,
            contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
        ) {
            ExpressiveCardHeader(title = "Termux Server Detected") {
                ExpressiveStatusPill(
                    text = "Companion",
                    containerColor = MaterialTheme.colorScheme.tertiary,
                    contentColor = MaterialTheme.colorScheme.onTertiary,
                )
            }
            Text(
                text = "An existing ${runtimeState.externalProbe.runtime ?: "Termux"} instance is already listening at ${runtimeState.externalProbe.baseUrl}. Standalone start is paused to avoid port conflicts.",
                style = MaterialTheme.typography.bodySmall,
            )
            ExpressiveActionWrap {
                FilledTonalButton(onClick = { onNavigateToTab(2) }) {
                    Text("Open APK Patcher", maxLines = 1)
                }
                OutlinedButton(onClick = { refreshLocalState() }) {
                    Text("Re-check", maxLines = 1)
                }
            }
        }
    }

    // 1. Vibrant SIFAS Pink Standalone Hero Card
    ExpressiveHeroCard {
        val (pillText, pillBg, pillFg) = when {
            embedded.state == "running" -> Triple(
                "Running",
                semantic.okContainer,
                semantic.onOkContainer,
            )
            embedded.state == "starting" -> Triple(
                "Starting",
                semantic.warnContainer,
                semantic.onWarnContainer,
            )
            embedded.state == "failed" -> Triple(
                "Error",
                MaterialTheme.colorScheme.errorContainer,
                MaterialTheme.colorScheme.onErrorContainer,
            )
            else -> Triple(
                "Stopped",
                MaterialTheme.colorScheme.surfaceContainerHigh,
                MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        ExpressiveCardHeader(
            title = "Standalone Server",
            titleStyle = heroTitleStyle,
        ) {
            ExpressiveStatusPill(
                text = pillText,
                containerColor = pillBg,
                contentColor = pillFg,
            )
        }

        Text(
            text = "Hosts SIFAS natively inside /data/data (ext4). Full server controls live in the Manage tab. Browser Web Dashboard is disabled in the APK.",
            style = MaterialTheme.typography.bodySmall,
        )

        ExpressiveActionWrap {
            ExpressiveStatusPill(
                text = settings.bindAddress,
                containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                contentColor = MaterialTheme.colorScheme.onSurface,
            )
            ExpressiveStatusPill(
                text = "Region ${settings.regionMode.uppercase()}",
                containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                contentColor = MaterialTheme.colorScheme.onSurface,
            )
            ExpressiveStatusPill(
                text = if (isLocalCdn) "Local Archive" else "CDN Provider",
                containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                contentColor = MaterialTheme.colorScheme.onSurface,
                icon = if (isLocalCdn) Icons.Rounded.Storage else Icons.Rounded.Cloud,
            )
            if (embedded.rssMib != null && isRunning) {
                ExpressiveStatusPill(
                    text = String.format("%.0f MiB RSS", embedded.rssMib),
                    containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                )
            }
        }

        if (runtimeState.busy) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }

        if (!embedded.lastError.isNullOrBlank()) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.errorContainer,
                contentColor = MaterialTheme.colorScheme.onErrorContainer,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = embedded.lastError,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(12.dp),
                )
            }
        }

        ExpressiveActionWrap {
            Button(
                onClick = {
                    val intent = Intent(context, IdolFestiveForegroundService::class.java).apply {
                        action = if (isRunning) {
                            IdolFestiveForegroundService.ACTION_STOP
                        } else {
                            IdolFestiveForegroundService.ACTION_START
                        }
                    }
                    if (isRunning) {
                        context.startService(intent)
                    } else {
                        ContextCompat.startForegroundService(context, intent)
                    }
                },
                enabled = !runtimeState.busy && (isRunning || workspace.isServerReady),
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.primary,
                    contentColor = MaterialTheme.colorScheme.onPrimary,
                ),
            ) {
                Icon(
                    imageVector = if (isRunning) Icons.Rounded.Stop else Icons.Rounded.PlayArrow,
                    contentDescription = null,
                    modifier = Modifier.padding(end = 6.dp),
                )
                Text(if (isRunning) "Stop Server" else "Start Server", maxLines = 1)
            }

            if (isRunning) {
                FilledTonalButton(
                    onClick = {
                        scope.launch {
                            context.startService(
                                Intent(context, IdolFestiveForegroundService::class.java)
                                    .setAction(IdolFestiveForegroundService.ACTION_STOP)
                            )
                            delay(600)
                            ContextCompat.startForegroundService(
                                context,
                                Intent(context, IdolFestiveForegroundService::class.java)
                                    .setAction(IdolFestiveForegroundService.ACTION_START)
                            )
                        }
                    },
                    enabled = !runtimeState.busy,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Refresh,
                        contentDescription = null,
                        modifier = Modifier.padding(end = 4.dp),
                    )
                    Text("Restart", maxLines = 1)
                }
            }

            FilledTonalButton(
                onClick = {
                    val candidates = listOf(
                        "com.klab.lovelive.allstars.global",
                        "com.klab.lovelive.allstars",
                        "com.klab.lovelive.allstars.idolfestive",
                    )
                    val launchIntent = candidates.firstNotNullOfOrNull { pkg ->
                        context.packageManager.getLaunchIntentForPackage(pkg)
                    }
                    if (launchIntent != null) {
                        context.startActivity(launchIntent)
                    } else {
                        statusNotice = "Patched SIFAS client not installed yet. Build and install it in the Patcher tab."
                    }
                },
            ) {
                Text("Launch SIFAS", maxLines = 1)
            }
        }
    }

    if (statusNotice != null) {
        Surface(
            shape = MaterialTheme.shapes.medium,
            color = MaterialTheme.colorScheme.secondaryContainer,
            contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                text = statusNotice!!,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(14.dp),
            )
        }
    }

    // 2. Asset Delivery Card: Host Locally vs CDN Provider
    ExpressiveSectionCard {
        ExpressiveCardHeader(title = "Asset Delivery Source") {
            ExpressiveStatusPill(
                text = if (isLocalCdn) "Offline Local" else "External CDN",
                containerColor = MaterialTheme.colorScheme.secondaryContainer,
                contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
            )
        }
        Text(
            text = "Serve game assets from internal .tar packs or point players to a CDN provider so you do not need 20+ GB on device.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )

        ExpressiveBinaryGroup(
            leftLabel = "Local Archive",
            rightLabel = "CDN Provider",
            leftSelected = isLocalCdn,
            onSelectLeft = {
                applyCdnConfig(
                    nextCdn = "idolfestive",
                    nextPartial = "mapped_file",
                    nextFallback = cdnFallbackEnabled,
                )
            },
            onSelectRight = {
                applyCdnConfig(
                    nextCdn = customCdnUrl.trim().ifEmpty { DEFAULT_PUBLIC_CDN_URL },
                    nextPartial = "range_request",
                    nextFallback = true,
                )
            },
        )

        if (isLocalCdn) {
            ExpressiveToggleRow(
                title = "Failsafe CDN fallback",
                subtitle = "Proxy missing local packs (such as JP assets) from the CDN URL below.",
                checked = cdnFallbackEnabled,
                enabled = !busyCdn,
                onCheckedChange = { nextFb ->
                    applyCdnConfig("idolfestive", "mapped_file", nextFb)
                },
            )
        } else {
            OutlinedTextField(
                value = customCdnUrl,
                onValueChange = { customCdnUrl = it },
                label = { Text("CDN Provider URL") },
                singleLine = true,
                shape = MaterialTheme.shapes.small,
                modifier = Modifier.fillMaxWidth(),
            )
            ExpressiveActionWrap {
                Button(
                    onClick = {
                        applyCdnConfig(
                            nextCdn = customCdnUrl.trim(),
                            nextPartial = "range_request",
                            nextFallback = customCdnUrl.isNotBlank(),
                        )
                    },
                    enabled = !busyCdn && customCdnUrl.isNotBlank(),
                ) {
                    Text("Apply CDN URL", maxLines = 1)
                }
            }
        }
    }

    // 3. Internal Workspace Readiness Card
    ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        ExpressiveCardHeader(title = "Internal Workspace") {
            ExpressiveStatusPill(
                text = if (workspace.isServerReady) "Ready" else "Setup Needed",
                containerColor = if (workspace.isServerReady) semantic.okContainer else semantic.warnContainer,
                contentColor = if (workspace.isServerReady) semantic.onOkContainer else semantic.onWarnContainer,
            )
        }

        ExpressiveActionWrap {
            ReadinessChip("GL Masterdata", workspace.hasGlDb)
            ReadinessChip("JP Masterdata", workspace.hasJpDb)
            ReadinessChip("Static DB", workspace.hasStatic)
            ReadinessChip("Init JSONs", workspace.hasInitJsons)
            ReadinessChip("RSA Keys", workspace.hasKeys)
            ExpressiveStatusPill(
                text = "TAR Packs: ${workspace.tarCount}",
                containerColor = MaterialTheme.colorScheme.secondaryContainer,
                contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
            )
        }

        ExpressiveActionWrap {
            FilledTonalButton(onClick = { onNavigateToTab(1) }) {
                Text("Open Manage Console", maxLines = 1)
            }
            if (!workspace.hasKeys) {
                OutlinedButton(
                    onClick = {
                        scope.launch {
                            busyKeygen = true
                            val res = withContext(Dispatchers.IO) {
                                NativeBridge.generateRsaKeysSafe(prefs.workspaceDir.absolutePath, 1024)
                            }
                            busyKeygen = false
                            workspace = prefs.inspectWorkspaceSummary()
                            statusNotice = if (res.ok) {
                                "Generated RSA keypair (SHA-1: ${res.data})."
                            } else {
                                "Key generation failed: ${res.error}"
                            }
                        }
                    },
                    enabled = !busyKeygen,
                ) {
                    Text(if (busyKeygen) "Generating..." else "Generate RSA Keys", maxLines = 1)
                }
            }
            OutlinedButton(onClick = { onNavigateToTab(3) }) {
                Text("Import Files", maxLines = 1)
            }
            OutlinedButton(onClick = { refreshLocalState() }) {
                Text("Refresh", maxLines = 1)
            }
        }
    }

    // 4. Listen Address & Active Region
    ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        Text(
            text = "Listen Address & Region",
            style = MaterialTheme.typography.titleMedium,
        )
        OutlinedTextField(
            value = bindAddress,
            onValueChange = { bindAddress = it },
            label = { Text("Bind address (host:port)") },
            supportingText = { Text("127.0.0.1:8080 for this phone only, or 0.0.0.0:8080 for Wi-Fi LAN.") },
            singleLine = true,
            shape = MaterialTheme.shapes.small,
            modifier = Modifier.fillMaxWidth(),
        )
        ExpressiveActionWrap {
            listOf("en" to "EN only", "all" to "All (GL+JP)", "jp" to "JP only").forEach { (code, label) ->
                ExpressiveFilterChip(
                    label = label,
                    selected = regionMode == code,
                    onClick = { regionMode = code },
                )
            }
        }
        Button(
            onClick = {
                if (!bindAddress.contains(':')) {
                    statusNotice = "Bind address must be host:port (for example 127.0.0.1:8080)."
                } else {
                    onUpdateSettings(
                        settings.copy(
                            bindAddress = bindAddress.trim(),
                            regionMode = regionMode,
                        )
                    )
                    statusNotice = "Saved network & region settings. Restart server if running."
                }
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Save Network Settings", maxLines = 1)
        }
    }
}

@Composable
private fun ReadinessChip(label: String, ok: Boolean) {
    val semantic = LocalIdolFestiveSemanticColors.current
    ExpressiveStatusPill(
        text = if (ok) "$label: OK" else "$label: Missing",
        containerColor = if (ok) semantic.okContainer else MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = if (ok) semantic.onOkContainer else MaterialTheme.colorScheme.onSurfaceVariant,
        icon = if (ok) Icons.Rounded.CheckCircle else null,
    )
}

@Composable
private fun ClientHomeContent(
    prefs: AppPreferences,
    settings: AppSettingsState,
    onUpdateSettings: (AppSettingsState) -> Unit,
    onNavigateToTab: (Int) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val semantic = LocalIdolFestiveSemanticColors.current
    val metrics = LocalIdolFestiveMetrics.current
    val heroTitleStyle = if (metrics.isCompactWidth) MaterialTheme.typography.titleLarge else MaterialTheme.typography.headlineSmall

    var identity by remember { mutableStateOf<ClientControlIdentity?>(null) }
    var parsedPairing by remember { mutableStateOf<ParsedPairingInfo?>(null) }
    var pairingInput by remember(settings.remotePairingBlob) { mutableStateOf(settings.remotePairingBlob) }
    var hostOverride by remember(settings.remoteHostOverride) { mutableStateOf(settings.remoteHostOverride) }
    var portOverride by remember(settings.remotePortOverride) {
        mutableStateOf(if (settings.remotePortOverride > 0) settings.remotePortOverride.toString() else "")
    }

    var lanPairStatus by remember { mutableStateOf(LanPairListenerStatus()) }
    var lanHosts by remember { mutableStateOf<List<DiscoveredLanHost>>(emptyList()) }
    var scanningLan by remember { mutableStateOf(false) }
    var remoteStatus by remember { mutableStateOf<JSONObject?>(null) }
    var offlineReport by remember { mutableStateOf<JSONObject?>(null) }
    var busy by remember { mutableStateOf(false) }
    var infoMessage by remember { mutableStateOf<String?>(null) }
    var errorMessage by remember { mutableStateOf<String?>(null) }
    var showManualAdvanced by remember { mutableStateOf(false) }
    var autoPairWlan by remember { mutableStateOf(true) }

    val deviceDisplayName = remember {
        val m = Build.MODEL.orEmpty().trim()
        val b = Build.BRAND.orEmpty().trim()
        when {
            m.isNotEmpty() && b.isNotEmpty() && !m.startsWith(b, ignoreCase = true) ->
                "${b.replaceFirstChar { it.uppercase() }} $m"
            m.isNotEmpty() -> m
            else -> "Android Controller"
        }
    }

    fun refreshIdentityAndPairing(blob: String) {
        scope.launch(Dispatchers.IO) {
            val idRes = NativeBridge.getOrCreateClientIdentitySafe(prefs.workspaceDir.absolutePath)
            if (idRes.ok && idRes.data != null) {
                identity = idRes.data
            }
            if (blob.isNotBlank()) {
                val pRes = NativeBridge.parsePairingBlobSafe(blob)
                parsedPairing = if (pRes.ok) pRes.data else null
            } else {
                parsedPairing = null
            }
        }
    }

    fun fetchHostTelemetry() {
        val blob = settings.remotePairingBlob.trim()
        if (blob.isBlank()) {
            errorMessage = "Pair with a desktop server first."
            return
        }
        scope.launch {
            busy = true
            errorMessage = null
            val stRes = withContext(Dispatchers.IO) {
                NativeBridge.remoteControlCallSafe(
                    prefs.workspaceDir.absolutePath,
                    blob,
                    JSONObject().put("method", "get_status"),
                    settings.remoteHostOverride,
                    settings.remotePortOverride,
                )
            }
            val rdRes = withContext(Dispatchers.IO) {
                NativeBridge.remoteControlCallSafe(
                    prefs.workspaceDir.absolutePath,
                    blob,
                    JSONObject().put("method", "get_offline_readiness"),
                    settings.remoteHostOverride,
                    settings.remotePortOverride,
                )
            }
            busy = false
            if (stRes.ok && stRes.data?.ok == true) {
                remoteStatus = stRes.data.data
                infoMessage = "Connected over encrypted Noise_IKpsk2 channel."
            } else {
                val rawErr = stRes.error ?: stRes.data?.error ?: "Could not reach desktop server."
                val missingPaths = rawErr.contains("could not locate", ignoreCase = true) ||
                    rawErr.contains("Workspace incomplete", ignoreCase = true) ||
                    rawErr.contains("masterdata", ignoreCase = true) ||
                    rawErr.contains("static_dir", ignoreCase = true)
                errorMessage = if (missingPaths) {
                    "Your desktop server is missing required file directories. Configure the folder paths on your PC in Desktop GUI -> Settings -> Data Paths, save, and restart the server.\n\nDetails: $rawErr"
                } else {
                    rawErr
                }
            }
            if (rdRes.ok && rdRes.data?.ok == true) {
                offlineReport = rdRes.data.data
            }
        }
    }

    LaunchedEffect(settings.remotePairingBlob) {
        refreshIdentityAndPairing(settings.remotePairingBlob)
        if (settings.remotePairingBlob.isNotBlank()) {
            fetchHostTelemetry()
        }
    }

    LaunchedEffect(lanPairStatus.listening, settings.remotePairingBlob, autoPairWlan) {
        if (!lanPairStatus.listening && settings.remotePairingBlob.isBlank() && autoPairWlan) {
            delay(600)
            val res = withContext(Dispatchers.IO) {
                NativeBridge.startLanPairListenerSafe(
                    prefs.workspaceDir.absolutePath,
                    deviceDisplayName,
                )
            }
            if (res.ok && res.data != null) {
                lanPairStatus = res.data
            } else if (!res.error.isNullOrBlank()) {
                errorMessage = res.error
            }
        }
    }

    LaunchedEffect(lanPairStatus.listening) {
        while (lanPairStatus.listening) {
            delay(750)
            val polled = withContext(Dispatchers.IO) { NativeBridge.getLanPairStatusSafe() }
            if (polled.ok && polled.data != null) {
                val st = polled.data
                lanPairStatus = st
                val blob = st.acceptedPairingBlob
                if (!blob.isNullOrBlank() && blob != settings.remotePairingBlob) {
                    withContext(Dispatchers.IO) { NativeBridge.stopLanPairListenerSafe() }
                    autoPairWlan = false
                    lanPairStatus = LanPairListenerStatus()
                    pairingInput = blob
                    hostOverride = ""
                    portOverride = ""
                    onUpdateSettings(
                        settings.copy(
                            remotePairingBlob = blob,
                            remoteHostOverride = "",
                            remotePortOverride = 0,
                        )
                    )
                    infoMessage = "Trusted server key accepted via WLAN handshake. Key stays valid across router IP changes or tunnels."
                    errorMessage = null
                    break
                }
                if (!st.lastError.isNullOrBlank()) {
                    errorMessage = st.lastError
                }
            }
        }
    }

    DisposableEffect(Unit) {
        onDispose {
            if (lanPairStatus.listening) {
                NativeBridge.stopLanPairListenerSafe()
            }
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

    if (infoMessage != null) {
        Surface(
            shape = MaterialTheme.shapes.medium,
            color = MaterialTheme.colorScheme.secondaryContainer,
            contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                text = infoMessage!!,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(14.dp),
            )
        }
    }

    // 1. Simple Connect to Desktop Server Hero Card
    ExpressiveHeroCard {
        val offerPending = lanPairStatus.pendingOffer != null
        val heroPill = when {
            offerPending -> "Confirm Code"
            parsedPairing != null -> "Paired"
            lanPairStatus.listening -> "Searching"
            else -> "Paused"
        }
        ExpressiveCardHeader(
            title = "Connect to Desktop Server",
            titleStyle = heroTitleStyle,
        ) {
            ExpressiveStatusPill(
                text = heroPill,
                containerColor = if (lanPairStatus.listening || parsedPairing != null) semantic.okContainer else MaterialTheme.colorScheme.surfaceContainerLow,
                contentColor = if (lanPairStatus.listening || parsedPairing != null) semantic.onOkContainer else MaterialTheme.colorScheme.onSurface,
                icon = Icons.Rounded.Wifi,
            )
        }

        Text(
            text = if (parsedPairing != null && !lanPairStatus.listening) {
                "This phone is paired with your desktop server and ready to use."
            } else {
                "1. Connect this phone and the computer to the same Wi-Fi.\n2. Open IdolFestive on the computer and press Find & Pair My Phone.\n3. Check that the 6-digit code matches, then tap Trust & Accept."
            },
            style = MaterialTheme.typography.bodySmall,
        )

        val offer = lanPairStatus.pendingOffer
        if (offer != null) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.surface,
                contentColor = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = "VERIFICATION CODE (SAS)",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        text = offer.sasCode,
                        fontSize = 28.sp,
                        fontWeight = FontWeight.Bold,
                        fontFamily = FontFamily.Monospace,
                        letterSpacing = 3.sp,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    Text(
                        text = "${offer.serverLabel} (${offer.peerIp}:${offer.controlPort})",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.secondary,
                    )
                    Text(
                        text = "Fingerprint: ${offer.serverFingerprint}",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            ExpressiveActionWrap {
                Button(
                    onClick = {
                        scope.launch(Dispatchers.IO) {
                            val res = NativeBridge.respondLanPairSafe(true)
                            if (res.ok && res.data != null) {
                                val blob = res.data.acceptedPairingBlob
                                NativeBridge.stopLanPairListenerSafe()
                                autoPairWlan = false
                                lanPairStatus = LanPairListenerStatus()
                                if (!blob.isNullOrBlank()) {
                                    pairingInput = blob
                                    hostOverride = ""
                                    portOverride = ""
                                    onUpdateSettings(
                                        settings.copy(
                                            remotePairingBlob = blob,
                                            remoteHostOverride = "",
                                            remotePortOverride = 0,
                                        )
                                    )
                                    infoMessage = "Connected. Trusted server key saved. Client Mode is ready."
                                    errorMessage = null
                                }
                            } else {
                                errorMessage = res.error ?: "Failed accepting handshake."
                            }
                        }
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.primary,
                        contentColor = MaterialTheme.colorScheme.onPrimary,
                    ),
                ) {
                    Text("Trust & Accept", maxLines = 1)
                }
                OutlinedButton(
                    onClick = {
                        scope.launch(Dispatchers.IO) {
                            val res = NativeBridge.respondLanPairSafe(false)
                            if (res.ok && res.data != null) {
                                lanPairStatus = res.data
                            }
                            infoMessage = "Rejected pairing offer."
                        }
                    },
                ) {
                    Text("Reject", maxLines = 1)
                }
            }
        } else if (lanPairStatus.listening) {
            Text(
                text = "Waiting for your computer... Open IdolFestive on the computer and press Find & Pair My Phone.",
                style = MaterialTheme.typography.bodySmall,
            )
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            OutlinedButton(
                onClick = {
                    autoPairWlan = false
                    scope.launch(Dispatchers.IO) {
                        val res = NativeBridge.stopLanPairListenerSafe()
                        if (res.ok && res.data != null) {
                            lanPairStatus = res.data
                        }
                    }
                },
            ) {
                Text("Pause Searching", maxLines = 1)
            }
        } else if (parsedPairing == null) {
            Button(
                onClick = {
                    errorMessage = null
                    infoMessage = null
                    autoPairWlan = true
                    scope.launch(Dispatchers.IO) {
                        val res = NativeBridge.startLanPairListenerSafe(
                            prefs.workspaceDir.absolutePath,
                            deviceDisplayName,
                        )
                        if (res.ok && res.data != null) {
                            lanPairStatus = res.data
                            infoMessage = "Searching for your desktop server on Wi-Fi."
                        } else {
                            errorMessage = res.error ?: "Failed starting WLAN pairing listener."
                        }
                    }
                },
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.primary,
                    contentColor = MaterialTheme.colorScheme.onPrimary,
                ),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text("Start Searching on Wi-Fi", maxLines = 1)
            }
        }
    }

    // 2. Trusted Server (Key-Pinned) Card
    ExpressiveSectionCard {
        ExpressiveCardHeader(title = "Trusted Desktop Server") {
            ExpressiveStatusPill(
                text = if (parsedPairing != null) "Key Pinned" else "Not Paired",
                containerColor = if (parsedPairing != null) semantic.okContainer else MaterialTheme.colorScheme.surfaceContainerHigh,
                contentColor = if (parsedPairing != null) semantic.onOkContainer else MaterialTheme.colorScheme.onSurfaceVariant,
                icon = Icons.Rounded.Key,
            )
        }

        if (parsedPairing != null) {
            val info = parsedPairing!!
            val effHost = settings.remoteHostOverride.ifBlank { info.host }
            val effPort = if (settings.remotePortOverride > 0) settings.remotePortOverride else info.port
            Text(
                text = "${info.label} | Endpoint: $effHost:$effPort\nKey: ${info.serverFingerprint}",
                style = MaterialTheme.typography.bodySmall,
                fontFamily = FontFamily.Monospace,
                color = MaterialTheme.colorScheme.secondary,
            )

            ExpressivePairedFields(
                firstWeight = 1.7f,
                secondWeight = 0.9f,
                first = { mod ->
                    OutlinedTextField(
                        value = hostOverride,
                        onValueChange = { hostOverride = it },
                        label = { Text("Host or Tunnel") },
                        placeholder = { Text(info.host) },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = mod,
                    )
                },
                second = { mod ->
                    OutlinedTextField(
                        value = portOverride,
                        onValueChange = { portOverride = it.filter(Char::isDigit) },
                        label = { Text("Port") },
                        placeholder = { Text(info.port.toString()) },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = mod,
                    )
                },
            )

            ExpressiveActionWrap {
                Button(
                    onClick = {
                        val p = portOverride.toIntOrNull()?.takeIf { it in 1..65535 } ?: 0
                        onUpdateSettings(
                            settings.copy(
                                remoteHostOverride = hostOverride.trim(),
                                remotePortOverride = p,
                            )
                        )
                        infoMessage = "Saved endpoint override without re-pairing."
                    },
                ) {
                    Text("Apply Host", maxLines = 1)
                }
                FilledTonalButton(
                    onClick = {
                        hostOverride = "127.0.0.1"
                        portOverride = info.port.toString()
                        onUpdateSettings(
                            settings.copy(
                                remoteHostOverride = "127.0.0.1",
                                remotePortOverride = info.port,
                            )
                        )
                        infoMessage = "Switched to USB loopback 127.0.0.1:${info.port}."
                    },
                ) {
                    Text("USB Local", maxLines = 1)
                }
                OutlinedButton(
                    onClick = {
                        scope.launch {
                            scanningLan = true
                            errorMessage = null
                            val res = withContext(Dispatchers.IO) { NativeBridge.discoverLanHostsSafe(1500) }
                            scanningLan = false
                            if (res.ok && res.data != null) {
                                lanHosts = res.data
                                if (res.data.isEmpty()) {
                                    infoMessage = "No WLAN servers replied on UDP 18089."
                                }
                            } else {
                                errorMessage = res.error ?: "WLAN scan failed."
                            }
                        }
                    },
                    enabled = !scanningLan,
                ) {
                    Text(if (scanningLan) "Scanning..." else "Scan WLAN", maxLines = 1)
                }
                FilledTonalButton(
                    onClick = { fetchHostTelemetry() },
                    enabled = !busy,
                ) {
                    Text(if (busy) "Connecting..." else "Fetch Status", maxLines = 1)
                }
                OutlinedButton(
                    onClick = {
                        scope.launch {
                            busy = true
                            val res = withContext(Dispatchers.IO) {
                                NativeBridge.remoteControlCallSafe(
                                    prefs.workspaceDir.absolutePath,
                                    settings.remotePairingBlob,
                                    JSONObject().put("method", "get_public_key"),
                                    settings.remoteHostOverride,
                                    settings.remotePortOverride,
                                )
                            }
                            busy = false
                            val pem = res.data?.data?.optString("pem", "") ?: ""
                            val sha1 = res.data?.data?.optString("sha1", "") ?: ""
                            if (res.ok && res.data?.ok == true && pem.isNotBlank()) {
                                withContext(Dispatchers.IO) {
                                    File(prefs.workspaceDir, "companion_publickey.pem")
                                        .writeText(pem, Charsets.UTF_8)
                                }
                                infoMessage = "Pulled server RSA public key for APK Patcher (SHA-1: $sha1)."
                                errorMessage = null
                            } else {
                                errorMessage = res.error ?: res.data?.error ?: "Failed pulling RSA key."
                            }
                        }
                    },
                    enabled = !busy,
                ) {
                    Text("Pull RSA Key", maxLines = 1)
                }
                Button(
                    onClick = { onNavigateToTab(1) },
                ) {
                    Text("Open Manage", maxLines = 1)
                }
            }

            if (lanHosts.isNotEmpty()) {
                HorizontalDivider()
                lanHosts.forEach { host ->
                    val targetPort = host.controlRpcPort ?: info.port
                    Surface(
                        shape = MaterialTheme.shapes.small,
                        color = MaterialTheme.colorScheme.surfaceContainerHigh,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = "${host.groupName} (${host.ip})",
                                    style = MaterialTheme.typography.labelLarge,
                                )
                                Text(
                                    text = "HTTP :${host.httpPort} | RPC ${host.controlRpcPort?.let { ":$it" } ?: "OFF"}",
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            FilledTonalButton(
                                onClick = {
                                    hostOverride = host.ip
                                    portOverride = targetPort.toString()
                                    onUpdateSettings(
                                        settings.copy(
                                            remoteHostOverride = host.ip,
                                            remotePortOverride = targetPort,
                                        )
                                    )
                                    infoMessage = "Switched endpoint to ${host.ip}:$targetPort."
                                },
                            ) {
                                Text("Use", maxLines = 1)
                            }
                        }
                    }
                }
            }

            if (remoteStatus != null) {
                val st = remoteStatus!!
                val rss = if (st.isNull("memory_rss_mib")) null else st.optDouble("memory_rss_mib")
                val users = st.optInt("user_count", 0)
                val uptime = st.optLong("uptime_secs", 0)
                val ver = st.optString("version", "0.1.0")
                val offlineOk = offlineReport?.optBoolean("fully_independent", false) == true
                HorizontalDivider()
                ExpressiveActionWrap {
                    ExpressiveStatusPill(
                        text = "Online v$ver",
                        containerColor = semantic.okContainer,
                        contentColor = semantic.onOkContainer,
                    )
                    ExpressiveStatusPill(
                        text = "$users accounts",
                        containerColor = MaterialTheme.colorScheme.secondaryContainer,
                        contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                    )
                    ExpressiveStatusPill(
                        text = "Uptime ${uptime / 60}m",
                        containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                        contentColor = MaterialTheme.colorScheme.onSurface,
                    )
                    if (rss != null) {
                        ExpressiveStatusPill(
                            text = String.format("%.0f MiB", rss),
                            containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                            contentColor = MaterialTheme.colorScheme.onSurface,
                        )
                    }
                    if (offlineReport != null) {
                        ExpressiveStatusPill(
                            text = if (offlineOk) "Offline Ready" else "CDN Dependent",
                            containerColor = if (offlineOk) semantic.okContainer else semantic.warnContainer,
                            contentColor = if (offlineOk) semantic.onOkContainer else semantic.onWarnContainer,
                        )
                    }
                }
            }
        } else {
            Text(
                text = "No desktop server paired yet. Use Wireless LAN Handshake above for zero copy-paste setup, or expand Manual Pairing below.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }

    // 3. Collapsible Advanced Manual Pairing
    ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable { showManualAdvanced = !showManualAdvanced },
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Advanced: Manual Key / Pairing Blob",
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.primary,
            )
            Icon(
                imageVector = if (showManualAdvanced) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                contentDescription = "Toggle manual pairing",
                tint = MaterialTheme.colorScheme.primary,
            )
        }

        AnimatedVisibility(visible = showManualAdvanced) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (identity != null) {
                    Text(
                        text = "Device Curve25519 Fingerprint: ${identity!!.fingerprint}",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                    )
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.surfaceContainerHighest,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = identity!!.publicKey,
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                            modifier = Modifier.padding(10.dp),
                        )
                    }
                    OutlinedButton(
                        onClick = {
                            val cm = context.getSystemService(ClipboardManager::class.java)
                            cm.setPrimaryClip(ClipData.newPlainText("idolfestive-pubkey", identity!!.publicKey))
                            infoMessage = "Copied device public key."
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Copy Device Public Key", maxLines = 1)
                    }
                }

                OutlinedTextField(
                    value = pairingInput,
                    onValueChange = { pairingInput = it },
                    label = { Text("Pairing string (idolfestive-pair-v1:...)") },
                    minLines = 2,
                    maxLines = 4,
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier.fillMaxWidth(),
                )
                ExpressiveActionWrap {
                    Button(
                        onClick = {
                            val clean = pairingInput.trim()
                            scope.launch(Dispatchers.IO) {
                                val check = NativeBridge.parsePairingBlobSafe(clean)
                                if (check.ok && check.data != null) {
                                    parsedPairing = check.data
                                    onUpdateSettings(
                                        settings.copy(
                                            remotePairingBlob = clean,
                                            remoteHostOverride = "",
                                            remotePortOverride = 0,
                                        )
                                    )
                                    infoMessage = "Saved manual pairing for ${check.data.label}."
                                    errorMessage = null
                                } else {
                                    errorMessage = check.error ?: "Invalid pairing string."
                                }
                            }
                        },
                        enabled = pairingInput.isNotBlank(),
                    ) {
                        Text("Save Pairing", maxLines = 1)
                    }
                    if (settings.remotePairingBlob.isNotBlank()) {
                        OutlinedButton(
                            onClick = {
                                pairingInput = ""
                                hostOverride = ""
                                portOverride = ""
                                parsedPairing = null
                                remoteStatus = null
                                autoPairWlan = true
                                onUpdateSettings(
                                    settings.copy(
                                        remotePairingBlob = "",
                                        remoteHostOverride = "",
                                        remotePortOverride = 0,
                                    )
                                )
                                infoMessage = "Cleared saved pairing. Searching for a desktop server again."
                            },
                        ) {
                            Text("Clear Pairing", maxLines = 1)
                        }
                    }
                }
            }
        }
    }
}
