package io.idolfestive.server.ui.setup

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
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
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import io.idolfestive.server.ExternalServerProbe
import io.idolfestive.server.ImportReceiverStatus
import io.idolfestive.server.NativeBridge
import io.idolfestive.server.data.AndroidLegalText
import io.idolfestive.server.data.AppMode
import io.idolfestive.server.data.AppPreferences
import io.idolfestive.server.data.AppSettingsState
import io.idolfestive.server.data.AppThemeMode
import io.idolfestive.server.ui.components.ExpressiveActionWrap
import io.idolfestive.server.ui.components.ExpressiveBinaryGroup
import io.idolfestive.server.ui.components.ExpressiveFilterChip
import io.idolfestive.server.ui.components.ExpressiveHeroCard
import io.idolfestive.server.ui.components.ExpressiveModeSwitch
import io.idolfestive.server.ui.components.ExpressiveSectionCard
import io.idolfestive.server.ui.components.ExpressiveStatusPill
import io.idolfestive.server.ui.components.ExpressiveToggleRow
import io.idolfestive.server.ui.theme.LocalIdolFestiveMetrics
import io.idolfestive.server.ui.theme.LocalIdolFestiveSemanticColors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

private const val SETUP_DEFAULT_CDN = ""

private val STEP_TITLES = listOf(
    "Welcome",
    "Non-monetization agreement",
    "Android SDK legal terms",
    "Notifications & battery",
    "Operating mode & workspace",
    "Network & asset delivery",
    "Local telemetry",
    "APKPure base APK",
    "SIFAS Pink Expressive theme",
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SetupWizardScreen(
    initialSettings: AppSettingsState,
    firstTimeMode: Boolean,
    onPreviewTheme: (AppThemeMode, Boolean) -> Unit,
    onComplete: (AppSettingsState) -> Unit,
    onExit: () -> Unit,
) {
    val context = LocalContext.current
    val prefs = remember { AppPreferences(context) }
    val scope = rememberCoroutineScope()
    val semantic = LocalIdolFestiveSemanticColors.current
    val metrics = LocalIdolFestiveMetrics.current

    var step by remember { mutableIntStateOf(0) }
    var nonMonetizationAgreed by remember { mutableStateOf(initialSettings.nonMonetizationAgreed) }
    var androidTermsAgreed by remember { mutableStateOf(initialSettings.androidTermsAgreed) }
    var appMode by remember { mutableStateOf(initialSettings.appMode) }
    var bindAddress by remember { mutableStateOf(initialSettings.bindAddress) }
    var regionMode by remember { mutableStateOf(initialSettings.regionMode) }
    var timezone by remember { mutableStateOf(initialSettings.timezone) }
    var useExternalCdn by remember { mutableStateOf(false) }
    var externalCdnUrl by remember { mutableStateOf(SETUP_DEFAULT_CDN) }
    var allowTelemetry by remember { mutableStateOf(initialSettings.allowLocalTelemetry) }
    var retentionDays by remember { mutableStateOf(initialSettings.crashRetentionDays.toString()) }
    var preferExternalTermux by remember { mutableStateOf(initialSettings.preferExternalTermux) }
    var themeMode by remember { mutableStateOf(initialSettings.themeMode) }
    var dynamicColor by remember { mutableStateOf(initialSettings.dynamicColor) }

    var termuxProbe by remember { mutableStateOf<ExternalServerProbe?>(null) }
    var probingTermux by remember { mutableStateOf(false) }
    var importStatus by remember { mutableStateOf(ImportReceiverStatus()) }
    var workspaceSummary by remember { mutableStateOf(prefs.inspectWorkspaceSummary()) }
    var validationError by remember { mutableStateOf<String?>(null) }

    val lifecycleOwner = LocalLifecycleOwner.current

    fun checkNotificationsGranted(): Boolean {
        return Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
    }

    fun checkBatteryUnrestricted(): Boolean {
        val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager
        return pm?.isIgnoringBatteryOptimizations(context.packageName) == true
    }

    var notificationsGranted by remember { mutableStateOf(checkNotificationsGranted()) }
    var batteryUnrestricted by remember { mutableStateOf(checkBatteryUnrestricted()) }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                notificationsGranted = checkNotificationsGranted()
                batteryUnrestricted = checkBatteryUnrestricted()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    val notifLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        notificationsGranted = granted || checkNotificationsGranted()
    }

    LaunchedEffect(step) {
        if (step == 3) {
            notificationsGranted = checkNotificationsGranted()
            batteryUnrestricted = checkBatteryUnrestricted()
        }
        if (step == 4) {
            workspaceSummary = prefs.inspectWorkspaceSummary()
            probingTermux = true
            val port = bindAddress.substringAfterLast(':', "8080").toIntOrNull() ?: 8080
            termuxProbe = withContext(Dispatchers.IO) {
                NativeBridge.probeExternalServerSafe(port).data
            }
            importStatus = withContext(Dispatchers.IO) {
                NativeBridge.getImportReceiverStatusSafe().data ?: ImportReceiverStatus()
            }
            probingTermux = false
        }
    }

    val totalSteps = STEP_TITLES.size
    val canAdvance = when (step) {
        1 -> nonMonetizationAgreed
        2 -> androidTermsAgreed
        else -> true
    }

    Scaffold(
        modifier = Modifier.imePadding(),
        topBar = {
            Column {
                TopAppBar(
                    title = {
                        Column {
                            Text(
                                text = "Step ${step + 1} of $totalSteps",
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                text = STEP_TITLES[step],
                                style = MaterialTheme.typography.titleMedium,
                            )
                        }
                    },
                    actions = {
                        if (!firstTimeMode) {
                            TextButton(onClick = onExit) {
                                Text("Exit setup", maxLines = 1)
                            }
                        }
                    },
                )
                LinearProgressIndicator(
                    progress = { (step + 1).toFloat() / totalSteps.toFloat() },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        bottomBar = {
            Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (step > 0) {
                        OutlinedButton(onClick = {
                            validationError = null
                            step -= 1
                        }) {
                            Text("Back", maxLines = 1)
                        }
                    } else {
                        Spacer(modifier = Modifier.width(8.dp))
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (step == 7) {
                            TextButton(onClick = {
                                validationError = null
                                step = 8
                            }) {
                                Text("Skip APK", maxLines = 1)
                            }
                        }
                        Button(
                            enabled = canAdvance,
                            onClick = {
                                validationError = null
                                if (step == 5 && appMode == AppMode.Standalone) {
                                    if (!bindAddress.contains(':')) {
                                        validationError = "Enter a valid host:port address (for example 127.0.0.1:8080)."
                                        return@Button
                                    }
                                    val cdnTarget = if (useExternalCdn) {
                                        externalCdnUrl.trim().ifEmpty { SETUP_DEFAULT_CDN }
                                    } else {
                                        "idolfestive"
                                    }
                                    val req = JSONObject().apply {
                                        put("method", "update_server_config")
                                        put("cdn_server", cdnTarget)
                                        put(
                                            "cdn_partial_file_capability",
                                            if (useExternalCdn) "range_request" else "mapped_file"
                                        )
                                        put("cdn_fallback_enabled", useExternalCdn)
                                        put("cdn_fallback_url", externalCdnUrl.trim().ifEmpty { SETUP_DEFAULT_CDN })
                                    }
                                    scope.launch(Dispatchers.IO) {
                                        NativeBridge.localControlCallSafe(prefs.workspaceDir.absolutePath, req)
                                    }
                                }
                                if (step == 6 && allowTelemetry) {
                                    val days = retentionDays.toIntOrNull()
                                    if (days == null || days !in 1..365) {
                                        validationError = "Retention days must be between 1 and 365."
                                        return@Button
                                    }
                                }
                                if (step < totalSteps - 1) {
                                    step += 1
                                } else {
                                    if (importStatus.running) {
                                        scope.launch(Dispatchers.IO) {
                                            NativeBridge.stopImportReceiverSafe()
                                        }
                                    }
                                    val finalSettings = initialSettings.copy(
                                        setupCompleted = true,
                                        nonMonetizationAgreed = true,
                                        androidTermsAgreed = true,
                                        appMode = appMode,
                                        bindAddress = bindAddress.trim().ifEmpty { "127.0.0.1:8080" },
                                        regionMode = regionMode,
                                        timezone = timezone.trim().ifEmpty { "Asia/Tokyo" },
                                        allowLocalTelemetry = allowTelemetry,
                                        crashRetentionDays = retentionDays.toIntOrNull()?.coerceIn(1, 365) ?: 14,
                                        preferExternalTermux = preferExternalTermux,
                                        themeMode = themeMode,
                                        dynamicColor = dynamicColor,
                                    )
                                    onComplete(finalSettings)
                                }
                            },
                        ) {
                            Text(
                                when (step) {
                                    0 -> "Begin setup"
                                    totalSteps - 1 -> "Finish setup"
                                    else -> "Continue"
                                },
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
        },
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = metrics.screenPaddingH, vertical = metrics.screenPaddingV),
            verticalArrangement = Arrangement.spacedBy(metrics.sectionSpacing),
        ) {
            if (validationError != null) {
                Surface(
                    shape = MaterialTheme.shapes.medium,
                    color = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = validationError!!,
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(14.dp),
                    )
                }
            }

            when (step) {
                0 -> {
                    ExpressiveHeroCard {
                        Text(
                            text = "Welcome to IdolFestive",
                            style = MaterialTheme.typography.headlineSmall,
                        )
                        Text(
                            text = "Host SIFAS directly on Android in Standalone Mode (with local archives or a CDN provider) or securely control your desktop idolfestive server in Client Mode.",
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                    InfoCard(
                        title = "App internal workspace (/data/data)",
                        body = prefs.workspaceDir.absolutePath,
                        mono = true,
                    )
                    InfoCard(
                        title = "Native controls only (No Web Dashboard)",
                        body = "All server management happens natively inside the app. No browser Web Dashboard is exposed by the APK.",
                    )
                }

                1 -> {
                    Text(
                        text = "Private non-commercial hosting only",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    ExpressiveSectionCard {
                        Text(
                            text = "You are hosting a private server for a copyrighted game service that reached End of Service (EOS). You agree that you will not monetize this service in any form, including paid access, paid currency, subscriptions, ads, or donations exchanged for perks.",
                            style = MaterialTheme.typography.bodyMedium,
                        )
                        Text(
                            text = "Failing to follow these rules means you agree that you alone will face any copyright or legal actions resulting from your server, and not the writers or contributors of this utility.",
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Checkbox(
                            checked = nonMonetizationAgreed,
                            onCheckedChange = { nonMonetizationAgreed = it },
                        )
                        Text(
                            text = "I agree not to monetize this service and accept sole legal responsibility if I violate these rules.",
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }

                2 -> {
                    Text(
                        text = "Android SDK License Agreement",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    Text(
                        text = "On-device APK alignment and signing use Android SDK conventions and Google's apksig library. Review the embedded agreement below.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Card(
                        shape = MaterialTheme.shapes.medium,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        colors = CardDefaults.cardColors(
                            containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(metrics.legalBoxHeight),
                    ) {
                        Column(
                            modifier = Modifier
                                .fillMaxSize()
                                .verticalScroll(rememberScrollState())
                                .padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                text = AndroidLegalText.SOURCE_URL,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.primary,
                            )
                            HorizontalDivider()
                            AndroidLegalText.paragraphs.forEachIndexed { idx, para ->
                                Text(
                                    text = para,
                                    style = MaterialTheme.typography.bodySmall,
                                    fontWeight = if (idx == 0) FontWeight.SemiBold else FontWeight.Normal,
                                )
                            }
                        }
                    }
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Checkbox(
                            checked = androidTermsAgreed,
                            onCheckedChange = { androidTermsAgreed = it },
                        )
                        Text(
                            text = "I have read and agree to the Android SDK License Agreement and take responsibility for personal APK modification.",
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }

                3 -> {
                    Text(
                        text = "Keep the server alive in background",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    Text(
                        text = "Standalone Mode runs in-process inside a Foreground Service so Android's Phantom Process Killer does not terminate it. Grant notification permission and unrestricted battery for best stability.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )

                    ExpressiveSectionCard(
                        containerColor = if (notificationsGranted) {
                            MaterialTheme.colorScheme.primaryContainer
                        } else {
                            MaterialTheme.colorScheme.surfaceContainer
                        },
                        contentColor = if (notificationsGranted) {
                            MaterialTheme.colorScheme.onPrimaryContainer
                        } else {
                            MaterialTheme.colorScheme.onSurface
                        },
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                                Text("Server status notification", style = MaterialTheme.typography.titleSmall)
                                Text(
                                    text = if (notificationsGranted) {
                                        "Granted (foreground server status enabled)"
                                    } else {
                                        "Required on Android 13+ to display the active server notification."
                                    },
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                            if (notificationsGranted) {
                                ExpressiveStatusPill(
                                    text = "Granted",
                                    containerColor = semantic.okContainer,
                                    contentColor = semantic.onOkContainer,
                                    icon = Icons.Rounded.CheckCircle,
                                )
                            }
                        }
                        if (!notificationsGranted && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            OutlinedButton(
                                onClick = { notifLauncher.launch(Manifest.permission.POST_NOTIFICATIONS) },
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text("Allow notification", maxLines = 1)
                            }
                        }
                    }

                    ExpressiveSectionCard(
                        containerColor = if (batteryUnrestricted) {
                            MaterialTheme.colorScheme.primaryContainer
                        } else {
                            MaterialTheme.colorScheme.surfaceContainer
                        },
                        contentColor = if (batteryUnrestricted) {
                            MaterialTheme.colorScheme.onPrimaryContainer
                        } else {
                            MaterialTheme.colorScheme.onSurface
                        },
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                                Text("Battery Unrestricted", style = MaterialTheme.typography.titleSmall)
                                Text(
                                    text = if (batteryUnrestricted) {
                                        "Granted (exempt from Android Doze throttling)"
                                    } else {
                                        "Prevents Android from pausing the server while SIFAS is running."
                                    },
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                            if (batteryUnrestricted) {
                                ExpressiveStatusPill(
                                    text = "Granted",
                                    containerColor = semantic.okContainer,
                                    contentColor = semantic.onOkContainer,
                                    icon = Icons.Rounded.CheckCircle,
                                )
                            }
                        }
                        if (!batteryUnrestricted) {
                            OutlinedButton(
                                onClick = {
                                    val intent = Intent(
                                        Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                                        Uri.parse("package:${context.packageName}"),
                                    )
                                    runCatching { context.startActivity(intent) }
                                },
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text("Open Battery Unrestricted setting", maxLines = 1)
                            }
                        }
                    }
                }

                4 -> {
                    Text(
                        text = "Choose how you want to use this APK",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    ExpressiveModeSwitch(
                        selectedMode = appMode,
                        onSelectMode = { appMode = it },
                    )
                    InfoCard(
                        title = if (appMode == AppMode.Standalone) "Standalone Mode" else "Client Mode",
                        body = if (appMode == AppMode.Standalone) {
                            "Runs the idolfestive server directly on this Android device with full native desktop-parity controls and Local Archive or CDN Provider asset delivery."
                        } else {
                            "Connects securely via Noise_IKpsk2 Wireless LAN Handshake to control your PC or Linux desktop idolfestive server from your phone."
                        },
                    )

                    if (appMode == AppMode.Standalone) {
                        ExpressiveSectionCard(
                            containerColor = if (termuxProbe?.detected == true) {
                                MaterialTheme.colorScheme.tertiaryContainer
                            } else {
                                MaterialTheme.colorScheme.surfaceContainerLow
                            },
                        ) {
                            Text(
                                text = when {
                                    probingTermux -> "Checking for an existing Termux server..."
                                    termuxProbe?.detected == true -> "External ${termuxProbe?.runtime ?: "Termux"} server detected"
                                    else -> "Internal workspace readiness"
                                },
                                style = MaterialTheme.typography.titleSmall,
                            )
                            Text(
                                text = "GL DB: ${if (workspaceSummary.hasGlDb) "OK" else "Missing"} | Static: ${if (workspaceSummary.hasStatic) "OK" else "Missing"} | Init JSONs: ${if (workspaceSummary.hasInitJsons) "OK" else "Missing"} | Keys: ${if (workspaceSummary.hasKeys) "OK" else "Missing"} | TARs: ${workspaceSummary.tarCount}",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            ExpressiveToggleRow(
                                title = "Auto-detect Termux Companion",
                                subtitle = "Avoid port collision if Termux is already hosting on this port.",
                                checked = preferExternalTermux,
                                onCheckedChange = { preferExternalTermux = it },
                            )
                            if (importStatus.running) {
                                Text(
                                    text = "Receiver active on ${importStatus.bindAddress} | PIN: ${importStatus.pin}",
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                            }
                            ExpressiveActionWrap {
                                OutlinedButton(onClick = {
                                    scope.launch(Dispatchers.IO) {
                                        val next = if (importStatus.running) {
                                            NativeBridge.stopImportReceiverSafe().data
                                        } else {
                                            NativeBridge.startImportReceiverSafe(
                                                workspaceRoot = prefs.workspaceDir.absolutePath,
                                                port = 18089,
                                                allowLan = false,
                                            ).data
                                        }
                                        if (next != null) importStatus = next
                                        workspaceSummary = prefs.inspectWorkspaceSummary()
                                    }
                                }) {
                                    Text(if (importStatus.running) "Stop Receiver" else "Start USB Receiver", maxLines = 1)
                                }
                                TextButton(onClick = { workspaceSummary = prefs.inspectWorkspaceSummary() }) {
                                    Text("Re-check", maxLines = 1)
                                }
                            }
                        }
                    }
                }

                5 -> {
                    Text(
                        text = if (appMode == AppMode.Standalone) "Network & Asset Delivery" else "Client Pairing Overview",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    if (appMode == AppMode.Standalone) {
                        OutlinedTextField(
                            value = bindAddress,
                            onValueChange = { bindAddress = it },
                            label = { Text("Server listen address") },
                            supportingText = { Text("Use 127.0.0.1:8080 for on-device play, or 0.0.0.0:8080 for Wi-Fi LAN.") },
                            singleLine = true,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Text("Active game regions", style = MaterialTheme.typography.labelLarge)
                        ExpressiveActionWrap {
                            listOf("en" to "EN only", "all" to "All (GL+JP)", "jp" to "JP only").forEach { (code, label) ->
                                ExpressiveFilterChip(
                                    label = label,
                                    selected = regionMode == code,
                                    onClick = { regionMode = code },
                                )
                            }
                        }
                        OutlinedTextField(
                            value = timezone,
                            onValueChange = { timezone = it },
                            label = { Text("Server timezone") },
                            singleLine = true,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        HorizontalDivider()
                        Text("Asset Delivery Source", style = MaterialTheme.typography.titleSmall)
                        ExpressiveBinaryGroup(
                            leftLabel = "Local Archive",
                            rightLabel = "CDN Provider",
                            leftSelected = !useExternalCdn,
                            onSelectLeft = { useExternalCdn = false },
                            onSelectRight = { useExternalCdn = true },
                        )
                        if (useExternalCdn) {
                            OutlinedTextField(
                                value = externalCdnUrl,
                                onValueChange = { externalCdnUrl = it },
                                label = { Text("CDN Provider URL") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    } else {
                        InfoCard(
                            title = "Secure Pairing Required",
                            body = "No pairing steps needed here. After finishing setup, the phone starts looking for your desktop server on Wi-Fi automatically. On the computer open IdolFestive, press Find & Pair My Phone, then tap Trust & Accept on the Home screen when the matching 6-digit code appears.",
                        )
                    }
                }

                6 -> {
                    Text(
                        text = "Local crash & Unity telemetry",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    Text(
                        text = "Patched SIFAS clients redirect Crashlytics, SmartBeat, and Unity error logs directly to your local server. Zero telemetry ever leaves your device.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    ExpressiveSectionCard {
                        ExpressiveToggleRow(
                            title = "Allow local telemetry collection",
                            subtitle = if (allowTelemetry) {
                                "Collect mode: stores crash and Unity logs locally in userdata.db."
                            } else {
                                "Sink mode: discards redirected telemetry with zero disk storage."
                            },
                            checked = allowTelemetry,
                            onCheckedChange = { allowTelemetry = it },
                        )
                        if (allowTelemetry) {
                            OutlinedTextField(
                                value = retentionDays,
                                onValueChange = { retentionDays = it.filter(Char::isDigit) },
                                label = { Text("Retention window (days, 1 to 365)") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }

                7 -> {
                    Text(
                        text = "Obtain SIFAS APK (APKPure)",
                        style = MaterialTheme.typography.headlineSmall,
                    )
                    InfoCard(
                        title = "No download links provided",
                        body = "Obtain the Love Live! School Idol Festival ALL STARS base APK from APKPure on your own. You can inspect, patch, align (16 KB), and sign it anytime inside the Patcher tab.",
                    )
                    InfoCard(
                        title = "Install tip (ADB / Shizuku)",
                        body = "Use ADB or Shizuku for 1-tap installation without Play Protect friction.",
                    )
                }

                8 -> {
                    ExpressiveHeroCard {
                        Text(
                            text = "SIFAS Pink Expressive",
                            style = MaterialTheme.typography.headlineSmall,
                        )
                        Text(
                            text = "Material 3 Expressive theme crafted with a SIFAS Pink palette, high-contrast tonal surfaces, and spring motion.",
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    ExpressiveActionWrap {
                        listOf(
                            AppThemeMode.System to "System",
                            AppThemeMode.Light to "Light",
                            AppThemeMode.Dark to "Dark",
                        ).forEach { (mode, label) ->
                            ExpressiveFilterChip(
                                label = label,
                                selected = themeMode == mode,
                                onClick = {
                                    themeMode = mode
                                    onPreviewTheme(mode, dynamicColor)
                                },
                            )
                        }
                    }
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        ExpressiveToggleRow(
                            title = "Material You wallpaper color",
                            subtitle = "Optional: replace SIFAS Pink with your Android wallpaper colors.",
                            checked = dynamicColor,
                            onCheckedChange = {
                                dynamicColor = it
                                onPreviewTheme(themeMode, it)
                            },
                        )
                    }
                    InfoCard(
                        title = "Ready to finish",
                        body = "Mode: ${if (appMode == AppMode.Standalone) "Standalone" else "Client Mode"} | Bind: $bindAddress | Region: $regionMode | Assets: ${if (useExternalCdn) "CDN Provider" else "Local Archive"}",
                    )
                }
            }
        }
    }
}

@Composable
private fun InfoCard(title: String, body: String, mono: Boolean = false) {
    ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        Text(text = title, style = MaterialTheme.typography.titleSmall)
        Text(
            text = body,
            style = MaterialTheme.typography.bodySmall,
            fontFamily = if (mono) FontFamily.Monospace else FontFamily.Default,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
