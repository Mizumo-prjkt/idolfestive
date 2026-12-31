package io.idolfestive.server.ui.screens

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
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
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import io.idolfestive.server.ImportReceiverStatus
import io.idolfestive.server.NativeBridge
import io.idolfestive.server.apk.ShizukuHelper
import io.idolfestive.server.apk.ShizukuStatus
import io.idolfestive.server.data.AppPreferences
import io.idolfestive.server.data.AppSettingsState
import io.idolfestive.server.data.AppThemeMode
import io.idolfestive.server.data.SafAssetImporter
import io.idolfestive.server.ui.components.ExpressiveActionWrap
import io.idolfestive.server.ui.components.ExpressiveCardHeader
import io.idolfestive.server.ui.components.ExpressiveFilterChip
import io.idolfestive.server.ui.components.ExpressiveSectionCard
import io.idolfestive.server.ui.components.ExpressiveStatusPill
import io.idolfestive.server.ui.components.ExpressiveToggleRow
import io.idolfestive.server.ui.theme.LocalIdolFestiveMetrics
import io.idolfestive.server.ui.theme.LocalIdolFestiveSemanticColors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

private const val PHANTOM_PROC_ADB_12 =
    "adb shell \"/system/bin/device_config set_sync_disabled_for_tests persistent\" && adb shell \"/system/bin/device_config put activity_manager max_phantom_processes 2147483647\""
private const val PHANTOM_PROC_ADB_13 =
    "adb shell settings put global settings_enable_monitor_phantom_procs false"

@Composable
fun SettingsScreen(
    settings: AppSettingsState,
    onUpdateSettings: (AppSettingsState) -> Unit,
    onOpenSetupWizard: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val prefs = remember { AppPreferences(context) }
    val scope = rememberCoroutineScope()
    val semantic = LocalIdolFestiveSemanticColors.current
    val metrics = LocalIdolFestiveMetrics.current
    val lifecycleOwner = LocalLifecycleOwner.current

    var importStatus by remember { mutableStateOf(ImportReceiverStatus()) }
    var allowLanImport by remember { mutableStateOf(false) }
    var selectedSafRegion by remember { mutableStateOf("All") }
    var selectedSafSlot by remember { mutableStateOf(SafAssetImporter.PRESET_SLOTS.first()) }
    var safBusy by remember { mutableStateOf(false) }
    var safProgress by remember { mutableStateOf<Float?>(null) }
    var safMessage by remember { mutableStateOf<String?>(null) }
    var freeBytes by remember { mutableStateOf(SafAssetImporter.availableInternalBytes(prefs.workspaceDir)) }

    var includeKeysInBackup by remember { mutableStateOf(false) }
    var backupMessage by remember { mutableStateOf<String?>(null) }

    var diagMessage by remember { mutableStateOf<String?>(null) }
    var shizukuStatus by remember { mutableStateOf(ShizukuHelper.checkStatus(context)) }
    var batteryUnrestricted by remember {
        mutableStateOf(
            context.getSystemService(PowerManager::class.java)
                ?.isIgnoringBatteryOptimizations(context.packageName) == true
        )
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                shizukuStatus = ShizukuHelper.checkStatus(context)
                batteryUnrestricted = context.getSystemService(PowerManager::class.java)
                    ?.isIgnoringBatteryOptimizations(context.packageName) == true
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    LaunchedEffect(Unit) {
        scope.launch(Dispatchers.IO) {
            importStatus = NativeBridge.getImportReceiverStatusSafe().data ?: ImportReceiverStatus()
        }
    }

    val safImportLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            safBusy = true
            safProgress = 0f
            safMessage = "Checking free space and streaming into /data/data..."
            val res = withContext(Dispatchers.IO) {
                SafAssetImporter.importDocument(
                    context = context,
                    workspaceDir = prefs.workspaceDir,
                    uri = uri,
                    slot = selectedSafSlot,
                    onProgress = { copied, total ->
                        if (total != null && total > 0L) {
                            safProgress = (copied.toFloat() / total.toFloat()).coerceIn(0f, 1f)
                        }
                    },
                )
            }
            safBusy = false
            safProgress = null
            safMessage = res.message
            freeBytes = SafAssetImporter.availableInternalBytes(prefs.workspaceDir)
        }
    }

    val exportBackupLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("application/zip")
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch(Dispatchers.IO) {
            val tmpZip = File(context.cacheDir, "idolfestive_user_backup_export.zip")
            val res = NativeBridge.createUserBackupSafe(
                prefs.workspaceDir.absolutePath,
                tmpZip.absolutePath,
                includeKeysInBackup,
            )
            if (res.ok && res.data != null && tmpZip.isFile) {
                runCatching {
                    context.contentResolver.openOutputStream(uri)?.use { out ->
                        tmpZip.inputStream().use { inp -> inp.copyTo(out) }
                    }
                }.onSuccess {
                    backupMessage = "Exported ${res.data.filesIncluded.joinToString(", ")} (${res.data.archiveSizeBytes / 1024} KiB). Copyrighted assets excluded."
                }.onFailure {
                    backupMessage = "Failed writing export document: ${it.message}"
                }
                tmpZip.delete()
            } else {
                backupMessage = "Backup failed: ${res.error}"
            }
        }
    }

    val restoreBackupLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch(Dispatchers.IO) {
            val tmpZip = File(context.cacheDir, "idolfestive_user_backup_restore.zip")
            val copied = runCatching {
                context.contentResolver.openInputStream(uri)?.use { inp ->
                    tmpZip.outputStream().use { out -> inp.copyTo(out) }
                }
            }
            if (copied.isFailure) {
                backupMessage = "Failed reading backup archive: ${copied.exceptionOrNull()?.message}"
                return@launch
            }
            val res = NativeBridge.restoreUserBackupSafe(
                prefs.workspaceDir.absolutePath,
                tmpZip.absolutePath,
                includeKeysInBackup,
            )
            tmpZip.delete()
            backupMessage = if (res.ok && res.data != null) {
                "Restored: ${res.data.restoredFiles.joinToString(", ")}"
            } else {
                "Restore failed: ${res.error}"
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
        // 1. SIFAS Pink Expressive Appearance & Setup Wizard
        ExpressiveSectionCard {
            ExpressiveCardHeader(title = "Appearance") {
                ExpressiveStatusPill(
                    text = if (settings.dynamicColor) "Wallpaper You" else "SIFAS Pink",
                    containerColor = MaterialTheme.colorScheme.primaryContainer,
                    contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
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
                        selected = settings.themeMode == mode,
                        onClick = { onUpdateSettings(settings.copy(themeMode = mode)) },
                    )
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                ExpressiveToggleRow(
                    title = "Material You wallpaper color",
                    subtitle = "Override SIFAS Pink Expressive palette with your Android wallpaper.",
                    checked = settings.dynamicColor,
                    onCheckedChange = { onUpdateSettings(settings.copy(dynamicColor = it)) },
                )
            }
            OutlinedButton(
                onClick = onOpenSetupWizard,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text("Open Setup Wizard", maxLines = 1)
            }
        }

        // 2. Workspace Importer (USB / LAN push into /data/data + SAF)
        ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
            Text("Workspace Importer (/data/data)", style = MaterialTheme.typography.titleMedium)
            Text(
                text = "Stream GL/JP databases, static manifests, or local .tar archives directly into internal ext4 storage over USB (adb forward tcp:18089 tcp:18089) or temporary Wi-Fi LAN.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ExpressiveToggleRow(
                title = "Allow Wi-Fi LAN upload",
                subtitle = "Bind temporary import receiver on 0.0.0.0:18089 instead of USB loopback.",
                checked = allowLanImport,
                enabled = !importStatus.running,
                onCheckedChange = { allowLanImport = it },
            )
            if (importStatus.running) {
                Text(
                    text = "Active: http://${importStatus.bindAddress} | PIN: ${importStatus.pin}\nReceived: ${importStatus.filesReceived} files (${String.format("%.1f", importStatus.bytesReceived / (1024.0 * 1024.0))} MiB)",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.Medium,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
            Button(
                onClick = {
                    scope.launch(Dispatchers.IO) {
                        val next = if (importStatus.running) {
                            NativeBridge.stopImportReceiverSafe().data
                        } else {
                            NativeBridge.startImportReceiverSafe(
                                workspaceRoot = prefs.workspaceDir.absolutePath,
                                port = 18089,
                                allowLan = allowLanImport,
                            ).data
                        }
                        if (next != null) importStatus = next
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(if (importStatus.running) "Stop Import Receiver" else "Start Import Receiver", maxLines = 1)
            }

            HorizontalDivider()
            Text(
                text = "Import from this device (free internal space: ${String.format("%.2f GiB", freeBytes / (1024.0 * 1024.0 * 1024.0))})",
                style = MaterialTheme.typography.titleSmall,
            )
            Text(
                text = "Filter by region (Global EN/KO/ZH, Japan JA, or Core keys/TAR archives):",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ExpressiveActionWrap {
                SafAssetImporter.REGIONS.forEach { region ->
                    ExpressiveFilterChip(
                        label = region,
                        selected = selectedSafRegion == region,
                        onClick = {
                            selectedSafRegion = region
                            val matching = SafAssetImporter.PRESET_SLOTS.filter {
                                region == "All" || it.region == region
                            }
                            if (matching.none { it.id == selectedSafSlot.id } && matching.isNotEmpty()) {
                                selectedSafSlot = matching.first()
                            }
                        },
                    )
                }
            }
            ExpressiveActionWrap {
                SafAssetImporter.PRESET_SLOTS
                    .filter { selectedSafRegion == "All" || it.region == selectedSafRegion }
                    .forEach { slot ->
                        ExpressiveFilterChip(
                            label = slot.label,
                            selected = selectedSafSlot.id == slot.id,
                            onClick = { selectedSafSlot = slot },
                        )
                    }
            }
            if (safBusy) {
                if (safProgress != null) {
                    LinearProgressIndicator(
                        progress = { safProgress!! },
                        modifier = Modifier.fillMaxWidth(),
                    )
                } else {
                    LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                }
            }
            OutlinedButton(
                onClick = { safImportLauncher.launch(arrayOf("*/*")) },
                enabled = !safBusy,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(if (safBusy) "Importing..." else "Pick File for ${selectedSafSlot.label}", maxLines = 1)
            }
            if (safMessage != null) {
                Text(
                    text = safMessage!!,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        }

        // 3. Compliance-Safe User State Backups
        ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
            Text("Compliance-Safe User Backups", style = MaterialTheme.typography.titleMedium)
            Text(
                text = "Exports userdata.db, serverstate.db, daily_theater_custom.db, and config.json. Encrypted game assets (.tar, masterdata, static, APKs) are strictly excluded.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(
                    checked = includeKeysInBackup,
                    onCheckedChange = { includeKeysInBackup = it },
                )
                Text(
                    text = "Include self-generated RSA keys (keep export private)",
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            ExpressiveActionWrap {
                FilledTonalButton(
                    onClick = { exportBackupLauncher.launch("idolfestive-user-backup.zip") },
                ) {
                    Text("Export Backup", maxLines = 1)
                }
                OutlinedButton(
                    onClick = { restoreBackupLauncher.launch(arrayOf("application/zip")) },
                ) {
                    Text("Restore Backup", maxLines = 1)
                }
            }
            if (backupMessage != null) {
                Text(
                    text = backupMessage!!,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        }

        // 4. Android Diagnostics, Battery & Shizuku
        ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
            Text("Android Diagnostics & Shizuku", style = MaterialTheme.typography.titleMedium)
            ExpressiveActionWrap {
                ExpressiveStatusPill(
                    text = if (batteryUnrestricted) "Battery: Unrestricted" else "Battery: Optimized",
                    containerColor = if (batteryUnrestricted) semantic.okContainer else semantic.warnContainer,
                    contentColor = if (batteryUnrestricted) semantic.onOkContainer else semantic.onWarnContainer,
                    icon = if (batteryUnrestricted) Icons.Rounded.CheckCircle else null,
                )
                ExpressiveStatusPill(
                    text = "Shizuku: ${shizukuStatus.label}",
                    containerColor = if (shizukuStatus == ShizukuStatus.Ready) semantic.okContainer else MaterialTheme.colorScheme.surfaceContainerHigh,
                    contentColor = if (shizukuStatus == ShizukuStatus.Ready) semantic.onOkContainer else MaterialTheme.colorScheme.onSurfaceVariant,
                    icon = if (shizukuStatus == ShizukuStatus.Ready) Icons.Rounded.CheckCircle else null,
                )
            }
            Text(
                text = "Standalone mode runs in-process inside a Foreground Service and avoids Phantom Process kills automatically. Use Shizuku or ADB helpers below for 1-tap APK installation or Termux setups.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ExpressiveActionWrap {
                when (shizukuStatus) {
                    ShizukuStatus.Ready -> {
                        Button(
                            onClick = {
                                scope.launch {
                                    diagMessage = "Applying Phantom Process fix via Shizuku..."
                                    val res = withContext(Dispatchers.IO) {
                                        ShizukuHelper.applyPhantomProcessMitigation()
                                    }
                                    diagMessage = res.output
                                }
                            },
                        ) {
                            Text("Fix Phantom Process (Shizuku)", maxLines = 1)
                        }
                    }
                    ShizukuStatus.PermissionRequired -> {
                        FilledTonalButton(
                            onClick = {
                                ShizukuHelper.requestPermission()
                                shizukuStatus = ShizukuHelper.checkStatus(context)
                            },
                        ) {
                            Text("Grant Shizuku Permission", maxLines = 1)
                        }
                    }
                    else -> {
                        OutlinedButton(
                            onClick = { shizukuStatus = ShizukuHelper.checkStatus(context) },
                        ) {
                            Text("Re-check Shizuku", maxLines = 1)
                        }
                    }
                }
                OutlinedButton(
                    onClick = {
                        val cm = context.getSystemService(ClipboardManager::class.java)
                        cm.setPrimaryClip(ClipData.newPlainText("phantom-12", PHANTOM_PROC_ADB_12))
                        diagMessage = "Copied Android 12 device_config ADB command."
                    },
                ) {
                    Text("Copy Android 12 ADB Fix", maxLines = 1)
                }
                OutlinedButton(
                    onClick = {
                        val cm = context.getSystemService(ClipboardManager::class.java)
                        cm.setPrimaryClip(ClipData.newPlainText("phantom-13", PHANTOM_PROC_ADB_13))
                        diagMessage = "Copied Android 13+ settings ADB command."
                    },
                ) {
                    Text("Copy Android 13+ ADB Fix", maxLines = 1)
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
                    ) {
                        Text("Battery Unrestricted", maxLines = 1)
                    }
                }
            }
            if (diagMessage != null) {
                Text(
                    text = diagMessage!!,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        }
    }
}
