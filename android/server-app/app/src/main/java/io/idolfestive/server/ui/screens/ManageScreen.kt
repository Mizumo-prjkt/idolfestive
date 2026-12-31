package io.idolfestive.server.ui.screens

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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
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
import io.idolfestive.server.NativeBridge
import io.idolfestive.server.NativeResult
import io.idolfestive.server.RemoteControlResponse
import io.idolfestive.server.data.AppMode
import io.idolfestive.server.data.AppPreferences
import io.idolfestive.server.data.AppSettingsState
import io.idolfestive.server.ui.components.ExpressiveActionWrap
import io.idolfestive.server.ui.components.ExpressiveBinaryGroup
import io.idolfestive.server.ui.components.ExpressiveCardHeader
import io.idolfestive.server.ui.components.ExpressiveFilterChip
import io.idolfestive.server.ui.components.ExpressiveHeroCard
import io.idolfestive.server.ui.components.ExpressivePairedFields
import io.idolfestive.server.ui.components.ExpressiveSectionCard
import io.idolfestive.server.ui.components.ExpressiveStatusPill
import io.idolfestive.server.ui.components.ExpressiveToggleRow
import io.idolfestive.server.ui.theme.LocalIdolFestiveMetrics
import io.idolfestive.server.ui.theme.LocalIdolFestiveSemanticColors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

private const val DEFAULT_CDN = ""

private fun formatUnixTs(ts: Long): String {
    if (ts <= 0L) return "Not set"
    val fmt = java.text.SimpleDateFormat("yyyy-MM-dd HH:mm", java.util.Locale.US)
    return fmt.format(java.util.Date(ts * 1000L))
}

private fun noticeCategoryName(cat: Int): String = when (cat) {
    1 -> "Team"
    2 -> "Scout"
    3 -> "Event"
    4 -> "Shop"
    else -> "Team"
}

private fun jsonList(obj: JSONObject?, key: String): List<JSONObject> {
    val arr = obj?.optJSONArray(key) ?: return emptyList()
    return List(arr.length()) { idx -> arr.optJSONObject(idx) ?: JSONObject() }
}

private fun formatBool(flag: Boolean): String = if (flag) "Yes" else "No"

@Composable
private fun ManageInfoRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(1f),
        )
        Text(
            text = value,
            style = MaterialTheme.typography.bodySmall,
            modifier = Modifier.weight(1.6f),
        )
    }
}

private data class PendingAction(val question: String, val run: () -> Unit)

private enum class ManageSection(val label: String) {
    Overview("Overview"),
    Accounts("Accounts"),
    Notices("Notices"),
    Events("Events"),
    Catalog("Catalog"),
    Config("CDN & Config"),
    Backups("Backups"),
    Logs("Logs"),
}

@Composable
fun ManageScreen(
    settings: AppSettingsState,
    onNavigateToHome: () -> Unit,
    modifier: Modifier = Modifier,
) {
    key(settings.appMode, settings.remotePairingBlob, settings.remoteHostOverride, settings.remotePortOverride) {
        ManageTarget(settings, onNavigateToHome, modifier)
    }
}

@Composable
private fun ManageTarget(settings: AppSettingsState, onNavigateToHome: () -> Unit, modifier: Modifier) {
    val context = LocalContext.current
    val prefs = remember { AppPreferences(context) }
    val scope = rememberCoroutineScope()
    val semantic = LocalIdolFestiveSemanticColors.current
    val metrics = LocalIdolFestiveMetrics.current

    val isClient = settings.appMode == AppMode.Client
    val clientPaired = settings.remotePairingBlob.isNotBlank()

    var activeSection by remember { mutableStateOf(ManageSection.Accounts) }
    var inFlight by remember { mutableIntStateOf(0) }
    val busy = inFlight > 0
    val scroll = rememberScrollState()
    var accountPage by remember { mutableStateOf("Players") }
    var detailPage by remember { mutableStateOf("Profile") }
    var eventPage by remember { mutableStateOf("Live event") }
    var noticePage by remember { mutableStateOf("News") }
    var catalogPage by remember { mutableStateOf("Members") }
    var configLoaded by remember { mutableStateOf(false) }
    var infoMsg by remember { mutableStateOf<String?>(null) }
    var errMsg by remember { mutableStateOf<String?>(null) }
    var pendingAction by remember { mutableStateOf<PendingAction?>(null) }
    var pendingExport by remember { mutableStateOf<JSONObject?>(null) }
    val saveExport = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        val export = pendingExport
        pendingExport = null
        if (uri != null && export != null) scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    val stream = context.contentResolver.openOutputStream(uri) ?: error("Cannot open the selected file")
                    stream.bufferedWriter().use { it.write(export.toString(2)) }
                }
            }
            result.onSuccess { infoMsg = "Saved the account export on this device." }
                .onFailure { errMsg = "Could not save the export: ${it.message}" }
        }
    }

    // Data models hydrated by unified ControlRequest calls
    var statusData by remember { mutableStateOf<JSONObject?>(null) }
    var readinessData by remember { mutableStateOf<JSONObject?>(null) }
    var catalogData by remember { mutableStateOf<JSONObject?>(null) }
    var accounts by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var selectedAccountId by remember { mutableStateOf<Long?>(null) }
    var accountDetail by remember { mutableStateOf<JSONObject?>(null) }
    var notices by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var noticeProfileData by remember { mutableStateOf<JSONObject?>(null) }
    var dtData by remember { mutableStateOf<JSONObject?>(null) }
    var activeEvent by remember { mutableStateOf<JSONObject?>(null) }
    var eventCatalog by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var durations by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var durationPreset by remember { mutableStateOf("7d") }
    var bannerPresets by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var eventPhase by remember { mutableStateOf("") }
    var leaderboardData by remember { mutableStateOf<JSONObject?>(null) }
    var customBanners by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var identifierBans by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var billingReceipts by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var backups by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var backupVerifyData by remember { mutableStateOf<JSONObject?>(null) }
    var crashReports by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var crashDetail by remember { mutableStateOf<JSONObject?>(null) }
    var logLines by remember { mutableStateOf<List<String>>(emptyList()) }
    var httpTraffic by remember { mutableStateOf<List<JSONObject>>(emptyList()) }

    // Form fields
    var newAccPassword by remember { mutableStateOf("") }
    var accName by remember { mutableStateOf("") }
    var accNickname by remember { mutableStateOf("") }
    var accMessage by remember { mutableStateOf("") }
    var accRank by remember { mutableStateOf("1") }
    var accTutorialPhase by remember { mutableStateOf("1") }
    var accGems by remember { mutableStateOf("0") }
    var accGold by remember { mutableStateOf("0") }
    var accCardExp by remember { mutableStateOf("0") }
    var accMemberCoins by remember { mutableStateOf("0") }
    var accBonusLp by remember { mutableStateOf("0") }
    var accAp by remember { mutableStateOf("0") }
    var accSubMonths by remember { mutableStateOf("1") }
    var accAutoRenew by remember { mutableStateOf(true) }
    var accDeliverVeteran by remember { mutableStateOf(true) }
    var accBanKind by remember { mutableStateOf("full") }
    var accBanDuration by remember { mutableStateOf("permanent") }
    var accBanTitle by remember { mutableStateOf("") }
    var accBanReason by remember { mutableStateOf("") }
    var accDeleteArmedId by remember { mutableStateOf<Long?>(null) }
    var idBanType by remember { mutableStateOf("ip") }
    var idBanValue by remember { mutableStateOf("") }
    var idBanDuration by remember { mutableStateOf("permanent") }
    var idBanTitle by remember { mutableStateOf("") }
    var idBanReason by remember { mutableStateOf("") }
    var idBanAllowLoopback by remember { mutableStateOf(false) }
    var billingQuery by remember { mutableStateOf("") }

    var noticeTitle by remember { mutableStateOf("") }
    var noticeBody by remember { mutableStateOf("") }
    var noticeCategory by remember { mutableIntStateOf(1) }
    var noticePinned by remember { mutableStateOf(false) }
    var noticeEditingId by remember { mutableStateOf<Int?>(null) }
    var noticeGroupName by remember { mutableStateOf("") }
    var noticeRulesText by remember { mutableStateOf("") }
    var noticeCommunityText by remember { mutableStateOf("") }
    var noticeShowRules by remember { mutableStateOf(true) }

    val initialCal = remember { java.util.Calendar.getInstance() }
    var dtLang by remember { mutableStateOf("en") }
    var dtMode by remember { mutableStateOf("latest") }
    var dtPinnedId by remember { mutableStateOf("") }
    var dtPreferCustom by remember { mutableStateOf(true) }
    var dtIncludeOfficial by remember { mutableStateOf(true) }
    var dtShowSpeakers by remember { mutableStateOf(false) }
    var dtEditingId by remember { mutableStateOf<Int?>(null) }
    var dtLangCode by remember { mutableStateOf("all") }
    var dtYear by remember { mutableStateOf(initialCal.get(java.util.Calendar.YEAR).toString()) }
    var dtMonth by remember { mutableStateOf((initialCal.get(java.util.Calendar.MONTH) + 1).toString()) }
    var dtDay by remember { mutableStateOf(initialCal.get(java.util.Calendar.DAY_OF_MONTH).toString()) }
    var dtTitle by remember { mutableStateOf("") }
    var dtDetail by remember { mutableStateOf("") }
    var dtEnabled by remember { mutableStateOf(true) }

    var eventIdInput by remember { mutableStateOf("") }
    var eventDaysInput by remember { mutableStateOf("7") }
    var leaderboardEventId by remember { mutableStateOf("") }
    var leaderboardSortVoltage by remember { mutableStateOf(false) }
    var leaderboardLimit by remember { mutableStateOf("100") }
    var forceDistribute by remember { mutableStateOf(false) }
    var resetTarget by remember { mutableStateOf<Int?>(null) }
    var bannerTitle by remember { mutableStateOf("") }
    var bannerKind by remember { mutableStateOf("pickup") }
    var bannerAsset by remember { mutableStateOf("@_c") }
    var bannerFeaturedIds by remember { mutableStateOf("") }
    var bannerDays by remember { mutableStateOf("7") }
    var bannerMasterId by remember { mutableStateOf("") }
    var bannerEnabled by remember { mutableStateOf(true) }
    var editingBanner by remember { mutableStateOf<JSONObject?>(null) }

    fun fillBanner(banner: JSONObject, editing: Boolean) {
        editingBanner = banner.takeIf { editing }
        bannerMasterId = editingBanner?.optString("gacha_master_id").orEmpty()
        bannerTitle = banner.optString("title")
        bannerKind = banner.optString("banner_kind", "pickup")
        bannerAsset = banner.optString("banner_image_asset", "@_c")
        bannerEnabled = banner.optBoolean("enabled", true)
        bannerFeaturedIds = banner.optJSONArray("featured_card_ids")?.join(", ").orEmpty()
        bannerDays = if (editing) "" else "7"
    }

    var backupLabelInput by remember { mutableStateOf("") }
    var backupDeleteArmedId by remember { mutableStateOf<String?>(null) }
    var backupRestoreArmedId by remember { mutableStateOf<String?>(null) }

    // Config & CDN fields
    var cdnServer by remember { mutableStateOf("idolfestive") }
    var cdnPartial by remember { mutableStateOf("mapped_file") }
    var localCdnPath by remember { mutableStateOf("") }
    var cdnFallbackEnabled by remember { mutableStateOf(false) }
    var cdnFallbackUrl by remember { mutableStateOf(DEFAULT_CDN) }
    var timezoneInput by remember { mutableStateOf("UTC") }
    var maintenanceUrl by remember { mutableStateOf("") }
    var tapBondGain by remember { mutableStateOf("20") }
    var missionMultiplier by remember { mutableStateOf("1") }
    var tutorialEnabled by remember { mutableStateOf(true) }
    var subscriptionMode by remember { mutableStateOf("free_auto") }
    var subGoldPrice by remember { mutableStateOf("100") }
    var subCoinPrice by remember { mutableStateOf("50") }
    var telemetryMode by remember { mutableStateOf("sink") }
    var crashRetentionDays by remember { mutableStateOf("30") }
    var resourceConfigType by remember { mutableStateOf("comfortable") }
    var autoJudgeType by remember { mutableStateOf(30) }
    var serverNoticeEnabled by remember { mutableStateOf(false) }
    var serverNoticeVersion by remember { mutableStateOf("1") }
    var serverNoticeTitle by remember { mutableStateOf("") }
    var serverNoticeMsg by remember { mutableStateOf("") }

    fun execControl(
        req: JSONObject,
        confirmation: String? = null,
        onSuccess: (JSONObject?) -> Unit,
    ) {
        if (confirmation != null) {
            pendingAction = PendingAction(confirmation) { execControl(req, onSuccess = onSuccess) }
            return
        }
        if (inFlight == 0) errMsg = null
        inFlight++
        scope.launch {
            val res: NativeResult<RemoteControlResponse> = withContext(Dispatchers.IO) {
                if (isClient) {
                    NativeBridge.remoteControlCallSafe(
                        workspaceRoot = prefs.workspaceDir.absolutePath,
                        pairingBlob = settings.remotePairingBlob,
                        requestJson = req,
                        hostOverride = settings.remoteHostOverride,
                        portOverride = settings.remotePortOverride,
                    )
                } else {
                    NativeBridge.localControlCallSafe(
                        workspaceRoot = prefs.workspaceDir.absolutePath,
                        requestJson = req,
                    )
                }
            }
            inFlight--
            if (res.ok && res.data?.ok == true) {
                onSuccess(res.data.data)
            } else {
                val rawErr = res.error ?: res.data?.error ?: "Control request failed."
                val missingDesktopPaths = isClient && (
                    rawErr.contains("could not locate", ignoreCase = true) ||
                        rawErr.contains("Workspace incomplete", ignoreCase = true) ||
                        rawErr.contains("not configured", ignoreCase = true) ||
                        rawErr.contains("masterdata", ignoreCase = true) ||
                        rawErr.contains("static_dir", ignoreCase = true) ||
                        rawErr.contains("local CDN", ignoreCase = true)
                    )
                errMsg = when {
                    isClient && rawErr.contains("unknown variant", ignoreCase = true) -> {
                        val mName = req.optString("method", "request")
                        "Paired PC server is running an older idolfestive binary that does not support '$mName'. Rebuild and restart your desktop idolfestive server for full parity."
                    }
                    missingDesktopPaths -> {
                        "Paired desktop server is missing required directories or asset paths. Configure them on your PC in Desktop GUI -> Settings -> Data Paths (or Assets & CDN), then save and restart the desktop server.\n\nDetails: $rawErr"
                    }
                    else -> rawErr
                }
            }
        }
    }

    fun jsonObjectList(arr: JSONArray?): List<JSONObject> {
        if (arr == null) return emptyList()
        return List(arr.length()) { idx -> arr.optJSONObject(idx) ?: JSONObject() }
    }

    fun populateAccountDetail(d: JSONObject?) {
        accountDetail = d
        val p = d?.optJSONObject("profile")
        accName = p?.optString("name", "") ?: ""
        accNickname = p?.optString("nickname", "") ?: ""
        accMessage = p?.optString("message", "") ?: ""
        accRank = (p?.optInt("rank", 1) ?: 1).toString()
        accTutorialPhase = (p?.optInt("tutorial_phase", 1) ?: 1).toString()
        accGems = (p?.optInt("free_sns_coin", 0) ?: 0).toString()
        accGold = (p?.optInt("game_money", 0) ?: 0).toString()
        accCardExp = (p?.optInt("card_exp", 0) ?: 0).toString()
        accMemberCoins = (p?.optInt("subscription_coin", 0) ?: 0).toString()
        accBonusLp = (p?.optInt("live_point_broken", 0) ?: 0).toString()
        accAp = (p?.optInt("activity_point_count", 0) ?: 0).toString()
        accAutoRenew = d?.optJSONObject("subscription")?.optBoolean("is_auto_renew") ?: false
    }

    fun loadAccountDetail(uid: Long) {
        if (selectedAccountId != uid) {
            accountDetail = null
            detailPage = "Profile"
            accDeleteArmedId = null
            accSubMonths = "1"
            accBanKind = "warning"
            accBanTitle = ""
            accBanReason = ""
            accBanDuration = "permanent"
        }
        selectedAccountId = uid
        execControl(JSONObject().put("method", "get_account_detail").put("user_id", uid)) { d ->
            if (selectedAccountId == uid && d?.optLong("user_id") == uid) populateAccountDetail(d)
        }
    }

    fun loadIdentifierBans() {
        execControl(
            JSONObject()
                .put("method", "list_identifier_bans")
                .put("active_only", false)
                .put("limit", 100)
        ) { d ->
            identifierBans = jsonObjectList(d?.optJSONArray("bans"))
        }
    }

    fun loadBillingReceipts() {
        val req = JSONObject()
            .put("method", "list_billing_receipts")
            .put("limit", 100)
        if (billingQuery.isNotBlank()) req.put("query", billingQuery.trim())
        execControl(req) { d ->
            billingReceipts = jsonObjectList(d?.optJSONArray("receipts"))
        }
    }

    fun applyDailyTheaterData(d: JSONObject?) {
        dtData = d
        val s = d?.optJSONObject("settings")
        dtMode = s?.optString("mode", "latest") ?: "latest"
        val pinned = s?.opt("pinned_id")
        dtPinnedId = if (pinned == null || pinned == JSONObject.NULL) "" else pinned.toString()
        dtPreferCustom = s?.optBoolean("prefer_custom_latest", true) ?: true
        dtIncludeOfficial = s?.optBoolean("include_official", true) ?: true
    }

    fun loadDailyTheater() {
        val language = dtLang
        execControl(
            JSONObject()
                .put("method", "get_daily_theater")
                .put("lang", dtLang)
        ) { d ->
            if (dtLang == language) applyDailyTheaterData(d)
        }
    }

    fun loadCurrentSection() {
        if (isClient && !clientPaired) return
        when (activeSection) {
            ManageSection.Overview -> {
                execControl(JSONObject().put("method", "get_status")) { d ->
                    statusData = d
                }
                execControl(JSONObject().put("method", "get_offline_readiness")) { d ->
                    readinessData = d
                }
            }
            ManageSection.Accounts -> execControl(JSONObject().put("method", "list_accounts")) { d ->
                accounts = jsonObjectList(d?.optJSONArray("accounts"))
                selectedAccountId?.let { loadAccountDetail(it) }
            }
            ManageSection.Notices -> {
                execControl(JSONObject().put("method", "list_notices")) { d ->
                    notices = jsonObjectList(d?.optJSONArray("notices"))
                }
                execControl(JSONObject().put("method", "get_notice_profile")) { d ->
                    noticeProfileData = d
                    val p = d?.optJSONObject("profile")
                    noticeGroupName = p?.optString("group_name", "") ?: ""
                    noticeRulesText = p?.optString("rules_text", "") ?: ""
                    noticeCommunityText = p?.optString("community_text", "") ?: ""
                    noticeShowRules = p?.optBoolean("show_rules_notice", true) ?: true
                }
                loadDailyTheater()
            }
            ManageSection.Events -> execControl(JSONObject().put("method", "list_events")) { d ->
                activeEvent = d?.optJSONObject("active_event")
                customBanners = jsonObjectList(d?.optJSONArray("custom_banners"))
                eventCatalog = jsonObjectList(d?.optJSONArray("catalog"))
                if (isClient && d != null && !d.has("catalog")) {
                    errMsg = "Paired PC server returned an older list_events payload without the event catalog. Rebuild and restart desktop idolfestive, then tap Reload."
                }
                durations = jsonList(d, "durations")
                bannerPresets = jsonList(d, "banner_presets")
                eventPhase = d?.optString("phase").orEmpty()
                resetTarget = null
                forceDistribute = false
                leaderboardData = null
                if (leaderboardEventId.isEmpty()) leaderboardEventId = activeEvent?.optString("event_id").orEmpty()
            }
            ManageSection.Catalog -> execControl(JSONObject().put("method", "get_catalog_summary")) { d ->
                catalogData = d
            }
            ManageSection.Config -> execControl(JSONObject().put("method", "get_server_config")) { d ->
                if (d != null) {
                    cdnServer = d.optString("cdn_server", "idolfestive")
                    cdnPartial = d.optString("cdn_partial_file_capability", "mapped_file")
                    localCdnPath = d.optString("local_cdn_path", "")
                    cdnFallbackEnabled = d.optBoolean("cdn_fallback_enabled", false)
                    cdnFallbackUrl = d.optString("cdn_fallback_url", DEFAULT_CDN).ifBlank { DEFAULT_CDN }
                    timezoneInput = d.optString("timezone", "UTC")
                    maintenanceUrl = d.optString("maintenance_url", "")
                    tapBondGain = d.optInt("tap_bond_gain", 20).toString()
                    missionMultiplier = d.optInt("mission_multiplier", 1).toString()
                    tutorialEnabled = d.optBoolean("tutorial", true)
                    subscriptionMode = d.optString("subscription_mode", "free_auto")
                    subGoldPrice = d.optInt("subscription_gold_price", 100).toString()
                    subCoinPrice = d.optInt("subscription_coin_price", 50).toString()
                    telemetryMode = d.optString("telemetry_mode", "sink")
                    crashRetentionDays = d.optInt("crash_retention_days", 30).toString()
                    resourceConfigType = d.optString("resource_config_type", "comfortable")
                    autoJudgeType = d.optInt("auto_judge_type", 30)
                    serverNoticeEnabled = d.optBoolean("server_notice_enabled", false)
                    serverNoticeVersion = d.optInt("server_notice_version", 1).toString()
                    serverNoticeTitle = d.optString("server_notice_title", "")
                    serverNoticeMsg = d.optString("server_notice_message", "")
                    configLoaded = true
                }
            }
            ManageSection.Backups -> {
                execControl(JSONObject().put("method", "list_backups")) { d ->
                    backups = jsonObjectList(d?.optJSONArray("backups"))
                }
                execControl(JSONObject().put("method", "list_crash_reports").put("limit", 40)) { d ->
                    crashReports = jsonObjectList(d?.optJSONArray("reports"))
                }
            }
            ManageSection.Logs -> {
                execControl(JSONObject().put("method", "get_logs").put("limit", 80)) { d ->
                    val arr = d?.optJSONArray("lines")
                    logLines = if (arr == null) emptyList() else List(arr.length()) { arr.optString(it) }
                }
                execControl(JSONObject().put("method", "get_http_traffic").put("limit", 50)) { d ->
                    httpTraffic = jsonList(d, "records")
                }
            }
        }
    }

    LaunchedEffect(activeSection, settings.appMode, settings.remotePairingBlob) {
        infoMsg = null
        errMsg = null
        configLoaded = false
        resetTarget = null
        accDeleteArmedId = null
        backupDeleteArmedId = null
        backupRestoreArmedId = null
        loadCurrentSection()
    }
    LaunchedEffect(activeSection, selectedAccountId, accountPage, detailPage, eventPage, noticePage, noticeEditingId) {
        scroll.scrollTo(0)
    }
    LaunchedEffect(errMsg, infoMsg) {
        if (errMsg != null || infoMsg != null) scroll.scrollTo(0)
    }

    pendingAction?.let { action ->
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { pendingAction = null },
            title = { Text(action.question) },
            dismissButton = { OutlinedButton(onClick = { pendingAction = null }) { Text("Cancel") } },
            confirmButton = {
                Button(
                    enabled = !busy,
                    onClick = {
                        pendingAction = null
                        action.run()
                    },
                ) { Text("Confirm") }
            },
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(scroll)
            .padding(horizontal = metrics.screenPaddingH, vertical = metrics.screenPaddingV),
        verticalArrangement = Arrangement.spacedBy(metrics.sectionSpacing),
    ) {
        // Target Mode Banner (wraps cleanly on compact phones)
        ExpressiveActionWrap {
            ExpressiveStatusPill(
                text = if (isClient) "Server: Paired PC" else "Server: This device",
                containerColor = if (isClient) MaterialTheme.colorScheme.tertiaryContainer else MaterialTheme.colorScheme.primaryContainer,
                contentColor = if (isClient) MaterialTheme.colorScheme.onTertiaryContainer else MaterialTheme.colorScheme.onPrimaryContainer,
            )
            OutlinedButton(
                onClick = { loadCurrentSection() },
                enabled = !busy && (!isClient || clientPaired),
            ) {
                Text("Refresh", maxLines = 1)
            }
        }

        // Empty state if Client Mode is unpaired
        if (isClient && !clientPaired) {
            ExpressiveHeroCard {
                Text(
                    text = "Client Mode Not Paired",
                    style = MaterialTheme.typography.headlineSmall,
                )
                Text(
                    text = "Open Connect Phone on your PC, then accept the pairing request on the Home tab.",
                    style = MaterialTheme.typography.bodyMedium,
                )
                Button(
                    onClick = onNavigateToHome,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.primary,
                        contentColor = MaterialTheme.colorScheme.onPrimary,
                    ),
                ) {
                    Text("Go to Home & Pair", maxLines = 1)
                }
            }
            return@Column
        }

        ExpressiveActionWrap {
            ManageSection.entries.forEach { sec ->
                ExpressiveFilterChip(
                    label = sec.label,
                    selected = activeSection == sec,
                    onClick = { if (!busy) activeSection = sec },
                )
            }
        }

        if (busy) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }

        if (errMsg != null) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.errorContainer,
                contentColor = MaterialTheme.colorScheme.onErrorContainer,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(errMsg!!, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(14.dp))
            }
        }

        if (infoMsg != null) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.secondaryContainer,
                contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                modifier = Modifier.fillMaxWidth(),
            ) {
                androidx.compose.foundation.text.selection.SelectionContainer {
                    Text(infoMsg!!, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(14.dp))
                }
            }
        }

        when (activeSection) {
            ManageSection.Overview -> {
                val s = statusData
                val r = readinessData
                ExpressiveHeroCard {
                    Text("Server Overview", style = MaterialTheme.typography.headlineSmall)
                    val running = s?.optBoolean("server_running", true) == true
                    if (s != null) ExpressiveStatusPill(
                        text = if (running) "Server Running" else "Server Stopped",
                        containerColor = if (running) semantic.okContainer else MaterialTheme.colorScheme.secondaryContainer,
                        contentColor = if (running) semantic.onOkContainer else MaterialTheme.colorScheme.onSecondaryContainer,
                    )
                    Text(
                        text = if (s == null) "Loading server status..." else "${s.optString("service", "idolfestive")} ${s.optString("version", "")} on ${s.optString("runtime", "unknown")}",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
                ExpressiveSectionCard {
                    Text("Runtime Status", style = MaterialTheme.typography.titleMedium)
                    if (s == null) {
                        Text("No status data loaded yet.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    } else {
                        ManageInfoRow("Run mode", s.optString("run_mode", s.optString("server_running", "false")))
                        val dataMode = s.optString("effective_data_mode", "")
                        if (dataMode.isNotBlank()) ManageInfoRow("Data mode", dataMode)
                        val rpcVer = s.optInt("rpc_version", 1)
                        ManageInfoRow("Control RPC", if (rpcVer >= 2) "v$rpcVer (Full Parity)" else "v$rpcVer (Outdated server)")
                        ManageInfoRow("Region mode", s.optString("region_mode", "unknown"))
                        ManageInfoRow("Bind address", s.optString("bind_address", "unknown"))
                        ManageInfoRow("Control address", s.optString("control_rpc_address", "unknown"))
                        ManageInfoRow("Web Admin", if (s.optBoolean("web_admin_enabled", false)) "Enabled" else "Disabled")
                        val userCount = s.opt("user_count")
                        ManageInfoRow("Accounts", if (userCount == null || userCount == JSONObject.NULL) "0" else userCount.toString())
                        ManageInfoRow("Authorized clients", s.optInt("authorized_clients", 0).toString())
                        ManageInfoRow("Uptime", "${s.optLong("uptime_secs", 0)} seconds")
                        val rss = s.optDouble("memory_rss_mib", -1.0)
                        ManageInfoRow("Memory RSS", if (rss >= 0.0) String.format(java.util.Locale.US, "%.1f MiB", rss) else "Unavailable")
                        ManageInfoRow("RSA XML SHA1", s.optString("rsa_xml_sha1", "Not generated"))
                    }
                }
                ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    Text("Offline Readiness", style = MaterialTheme.typography.titleMedium)
                    if (r == null) {
                        Text("Checking offline readiness...", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    } else {
                        ExpressiveStatusPill(
                            text = if (r.optBoolean("fully_independent", false)) "Fully Offline Ready" else "Needs Attention",
                            containerColor = if (r.optBoolean("fully_independent", false)) semantic.okContainer else MaterialTheme.colorScheme.errorContainer,
                            contentColor = if (r.optBoolean("fully_independent", false)) semantic.onOkContainer else MaterialTheme.colorScheme.onErrorContainer,
                        )
                        ManageInfoRow("Indexed assets", r.optInt("indexed_assets", 0).toString())
                        ManageInfoRow("Tar archives", r.optInt("tar_archive_count", 0).toString())
                        ManageInfoRow("Unpacked roots", r.optInt("unpacked_root_count", 0).toString())
                        val matched = r.opt("matched_metapacks")
                        val total = r.opt("total_metapacks")
                        ManageInfoRow("Matched metapacks", if (matched == null || matched == JSONObject.NULL) "Not scanned" else "$matched / ${total ?: "?"}")
                        val checks = jsonList(r, "checks")
                        checks.forEach { check ->
                            val passed = check.optBoolean("passed", false)
                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    text = "${if (passed) "OK" else "FAIL"} ${check.optString("label", check.optString("key", "Check"))}",
                                    style = MaterialTheme.typography.labelLarge,
                                    color = if (passed) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error,
                                )
                                Text(
                                    text = check.optString("detail", ""),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        val blockers = r.optJSONArray("blocking_reasons")
                        if (blockers != null && blockers.length() > 0) {
                            HorizontalDivider()
                            Text("Blocking reasons", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.error)
                            if (isClient) {
                                Text(
                                    text = "Configure missing server directories or local CDN paths on your PC in Desktop GUI -> Settings -> Data Paths / Assets & CDN.",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            for (i in 0 until blockers.length()) {
                                Text(
                                    text = "- ${blockers.optString(i)}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.error,
                                )
                            }
                        }
                    }
                }
                ExpressiveActionWrap {
                    Button(onClick = { loadCurrentSection() }, enabled = !busy) { Text("Refresh Overview", maxLines = 1) }
                }
            }

            ManageSection.Catalog -> {
                val c = catalogData
                ExpressiveSectionCard {
                    ExpressiveCardHeader(title = "Game Catalog") {
                        OutlinedButton(onClick = { loadCurrentSection() }, enabled = !busy) {
                            Text("Refresh", maxLines = 1)
                        }
                    }
                    if (c == null) {
                        Text("Loading catalog summary...", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    } else if (c.optBoolean("available", true).not()) {
                        Text(
                            text = c.optString("note", "Catalog data is not available in the current runtime mode."),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        val langs = c.optJSONArray("languages")
                        if (langs != null && langs.length() > 0) {
                            val names = List(langs.length()) { langs.optString(it) }.joinToString(", ")
                            ManageInfoRow("Loaded languages", names)
                        }
                        val counts = c.optJSONObject("counts")
                        if (counts != null) {
                            ManageInfoRow("Members", counts.optInt("members", 0).toString())
                            ManageInfoRow("Cards", counts.optInt("cards", 0).toString())
                            ManageInfoRow("Lives", counts.optInt("lives", 0).toString())
                            ManageInfoRow("Gacha banners", counts.optInt("gachas", 0).toString())
                            ManageInfoRow("Trades", "${counts.optInt("trades", 0)} (${counts.optInt("trade_products", 0)} products)")
                            ManageInfoRow("Missions", counts.optInt("missions", 0).toString())
                            ManageInfoRow("Live difficulties", counts.optInt("difficulties", 0).toString())
                            ManageInfoRow("Training trees", counts.optInt("training_trees", 0).toString())
                            ManageInfoRow("NG words", counts.optInt("ng_words", 0).toString())
                        }
                        ManageInfoRow("Asset packs", "${c.optInt("asset_metapacks", 0)} metapacks / ${c.optInt("asset_packs", 0)} packs")
                        ManageInfoRow("Assets indexed", formatBool(c.optBoolean("assets_indexed", false)))
                    }
                }
                if (c != null && c.optBoolean("available", true)) {
                    ManagePicker(listOf("Members", "Cards", "Lives", "Scouting"), catalogPage) { catalogPage = it }
                    val members = jsonList(c, "members")
                    if (catalogPage == "Members") {
                        ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                            Text("Members (${members.size})", style = MaterialTheme.typography.titleMedium)
                            ManageRows(members, "Find a member") { _, m ->
                                val extra = listOfNotNull(
                                    m.optString("group", "").takeIf { it.isNotBlank() }?.let { "Group $it" },
                                    "${m.optInt("card_count", 0)} cards",
                                ).joinToString(" | ")
                                Text(
                                    text = "#${m.optInt("id", 0)} ${m.optString("name", "")} ($extra)",
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                        }
                    }
                    val cards = jsonList(c, "cards")
                    if (catalogPage == "Cards") {
                        ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                            Text("Cards (${cards.size})", style = MaterialTheme.typography.titleMedium)
                            ManageRows(cards, "Member name or card ID") { _, card ->
                                Text(
                                    text = "#${card.optInt("id", 0)} ${card.optString("member_name", "")} | Rarity ${card.optInt("rarity", 0)} | Attr ${card.optInt("attribute", 0)} | Slots ${card.optInt("passive_slots", 0)}",
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                        }
                    }
                    val lives = jsonList(c, "lives")
                    if (catalogPage == "Lives") {
                        ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                            Text("Lives (${lives.size})", style = MaterialTheme.typography.titleMedium)
                            ManageRows(lives, "Song title or live ID") { _, live ->
                                Text(
                                    text = "#${live.optInt("live_id", 0)} ${live.optString("name", "")} | ${live.optInt("difficulty_count", 0)} difficulties${if (live.optBoolean("is_2d", false)) " | 2D" else ""}",
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                        }
                    }
                    val gachas = jsonList(c, "gachas")
                    if (catalogPage == "Scouting") {
                        ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                            Text("Gacha Banners (${gachas.size})", style = MaterialTheme.typography.titleMedium)
                            ManageRows(gachas, "Banner title or ID") { _, g ->
                                Text(
                                    text = "#${g.optInt("gacha_master_id", 0)} ${g.optString("title", "")} | ${g.optInt("draw_count", 0)} draws | ${g.optInt("group_count", 0)} groups",
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                        }
                    }
                }
            }

            ManageSection.Accounts -> {
                if (selectedAccountId == null) {
                    ManagePicker(listOf("Players", "Create", "Identifier bans", "Receipts"), accountPage) {
                        accountPage = it
                        if (it == "Identifier bans") loadIdentifierBans()
                        if (it == "Receipts") loadBillingReceipts()
                    }
                }
                if (accountPage == "Create") ExpressiveSectionCard {
                    Text("Create New Account", style = MaterialTheme.typography.titleMedium)
                    OutlinedTextField(
                        value = newAccPassword,
                        onValueChange = { newAccPassword = it },
                        label = { Text("Transfer password (optional, auto-generated if blank)") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Button(
                        onClick = {
                            val req = JSONObject().put("method", "create_account")
                            if (newAccPassword.isNotBlank()) {
                                req.put("transfer_password", newAccPassword.trim())
                            }
                            execControl(req) { d ->
                                val uid = d?.optLong("user_id")
                                val pw = d?.optString("transfer_password", "")
                                infoMsg = "Created account #$uid | Transfer Password: $pw"
                                accountPage = "Players"
                                newAccPassword = ""
                                loadCurrentSection()
                            }
                        },
                        enabled = !busy,
                    ) {
                        Text("+ Create Account", maxLines = 1)
                    }
                }

                if (accountPage == "Players" && selectedAccountId == null) {
                Text(
                    text = "Registered Accounts (${accounts.size})",
                    style = MaterialTheme.typography.titleMedium,
                )

                if (accounts.isEmpty()) {
                    ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                        Text(
                            text = "No player accounts found yet.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                } else {
                    ManageRows(accounts, "Player name or account ID", 5) { _, acc ->
                        val uid = acc.optLong("user_id", 0)
                        val name = acc.optString("name", "Player")
                        val rank = acc.optInt("rank", 1)
                        val gems = acc.optInt("free_sns_coin", 0)
                        val gold = acc.optInt("game_money", 0)
                        val banned = acc.optBoolean("is_banned", false)
                        ExpressiveSectionCard {
                            ExpressiveCardHeader(title = "#$uid  $name") {
                                ExpressiveStatusPill(
                                    text = if (banned) "Banned" else "Rank $rank",
                                    containerColor = if (banned) MaterialTheme.colorScheme.errorContainer else MaterialTheme.colorScheme.primaryContainer,
                                    contentColor = if (banned) MaterialTheme.colorScheme.onErrorContainer else MaterialTheme.colorScheme.onPrimaryContainer,
                                )
                            }
                            Text(
                                text = "Star Gems: $gems  |  Gold: $gold",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.secondary,
                            )
                            ExpressiveActionWrap {
                                FilledTonalButton(
                                    onClick = { loadAccountDetail(uid) },
                                    enabled = !busy,
                                ) {
                                    Text("Details", maxLines = 1)
                                }
                                Button(
                                    onClick = {
                                        val req = JSONObject().apply {
                                            put("method", "add_present")
                                            put("user_id", uid)
                                            put("content_type", 1)
                                            put("content_id", 0)
                                            put("amount", 10000)
                                            put("title", "Gift: 10,000 Star Gems")
                                        }
                                        execControl(req, "Send 10,000 Star Gems to $name (#$uid)?") {
                                            infoMsg = "Sent +10,000 Star Gems to #$uid ($name)."
                                        }
                                    },
                                    enabled = !busy,
                                ) {
                                    Text("+10k Gems", maxLines = 1)
                                }
                                FilledTonalButton(
                                    onClick = {
                                        val req = JSONObject().apply {
                                            put("method", "add_present")
                                            put("user_id", uid)
                                            put("content_type", 10)
                                            put("content_id", 0)
                                            put("amount", 1000000)
                                            put("title", "Gift: 1,000,000 Gold")
                                        }
                                        execControl(req, "Send 1,000,000 Gold to $name (#$uid)?") {
                                            infoMsg = "Sent +1,000,000 Gold to #$uid ($name)."
                                        }
                                    },
                                    enabled = !busy,
                                ) {
                                    Text("+1M Gold", maxLines = 1)
                                }
                                OutlinedButton(
                                    onClick = {
                                        execControl(
                                            JSONObject()
                                                .put("method", "set_transfer_code")
                                                .put("user_id", uid),
                                            "Replace the transfer password for $name (#$uid)?",
                                        ) { d ->
                                            infoMsg = "New Transfer Password for #$uid: ${d?.optString("transfer_password")}"
                                        }
                                    },
                                    enabled = !busy,
                                ) {
                                    Text("Transfer Code", maxLines = 1)
                                }
                                OutlinedButton(
                                    onClick = {
                                        execControl(
                                            JSONObject()
                                                .put("method", "kick_account_session")
                                                .put("user_id", uid),
                                            "Sign $name (#$uid) out of the game?",
                                        ) {
                                            infoMsg = "Kicked active session for #$uid."
                                        }
                                    },
                                    enabled = !busy,
                                ) {
                                    Text("Kick", maxLines = 1)
                                }
                                FilledTonalButton(
                                    onClick = {
                                        execControl(
                                            JSONObject()
                                                .put("method", "set_account_ban")
                                                .put("user_id", uid)
                                                .put("banned", !banned),
                                            if (banned) "Unban $name (#$uid)?" else "Ban $name (#$uid)?",
                                        ) {
                                            infoMsg = if (banned) "Unbanned #$uid." else "Banned #$uid."
                                            loadCurrentSection()
                                        }
                                    },
                                    enabled = !busy,
                                    colors = if (!banned) {
                                        ButtonDefaults.filledTonalButtonColors(
                                            containerColor = MaterialTheme.colorScheme.errorContainer,
                                            contentColor = MaterialTheme.colorScheme.onErrorContainer,
                                        )
                                    } else {
                                        ButtonDefaults.filledTonalButtonColors(
                                            containerColor = semantic.okContainer,
                                            contentColor = semantic.onOkContainer,
                                        )
                                    },
                                ) {
                                    Text(if (banned) "Unban" else "Ban", maxLines = 1)
                                }
                            }
                        }
                    }
                }

                }
                val detailUid = selectedAccountId
                val d = accountDetail
                if (detailUid != null) {
                    androidx.activity.compose.BackHandler {
                        selectedAccountId = null
                        accountDetail = null
                    }
                    ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                        ExpressiveCardHeader(title = "Account #$detailUid Details") {
                            FilledTonalButton(
                                onClick = {
                                    selectedAccountId = null
                                    accountDetail = null
                                    accDeleteArmedId = null
                                },
                            ) {
                                Text("Close", maxLines = 1)
                            }
                        }
                        if (d == null) {
                            Text(
                                text = if (busy) "Loading account details..." else "Could not load account details. Tap Refresh to retry.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        } else {
                            val summary = d.optJSONObject("summary")
                            val sub = d.optJSONObject("subscription")
                            val counts = d.optJSONObject("counts")
                            ManageInfoRow("Name", d.optString("name", ""))
                            ManageInfoRow("Rank", summary?.optInt("rank", 0)?.toString() ?: "0")
                            ManageInfoRow("Last login", formatUnixTs(summary?.optLong("last_login_at", 0) ?: 0))
                            ManageInfoRow("Transfer password", if (d.optBoolean("has_transfer_password", false)) "Set" else "Not set")
                            ManagePicker(listOf("Profile", "Inventory", "Pass", "Moderation", "Presents", "History", "Account"), detailPage) {
                                detailPage = it
                                accDeleteArmedId = null
                            }
                            if (detailPage == "Inventory") {
                                counts?.keys()?.forEach { key ->
                                    ManageInfoRow(key.replace('_', ' ').replaceFirstChar { it.uppercase() }, counts.optString(key))
                                }
                                Text("Inventory", style = MaterialTheme.typography.titleSmall)
                                ManageRows(jsonList(d, "contents"), "Content type or ID") { _, item ->
                                    ManageInfoRow("Type ${item.optInt("content_type")} • #${item.optInt("content_id")}", item.optString("content_amount"))
                                }
                            }
                            if (detailPage == "Profile") {
                            d.optJSONObject("profile")?.let { profile ->
                                ManageInfoRow("Login days", profile.optString("login_days"))
                                ManageInfoRow("Rank EXP", profile.optString("exp"))
                                ManageInfoRow("Friend limit", profile.optString("max_friend_num"))
                                ManageInfoRow("Best live score", profile.optString("live_max_score"))
                                ManageInfoRow("Best combo", profile.optString("live_max_combo"))
                                ManageInfoRow("Favorite member", "#${profile.optInt("favorite_member_id")}")
                                ManageInfoRow("Full LP", formatUnixTs(profile.optLong("live_point_full_at")))
                                ManageInfoRow("AP reset", formatUnixTs(profile.optLong("activity_point_reset_at")))
                            }
                            HorizontalDivider()
                            Text("Profile & Currencies", style = MaterialTheme.typography.titleSmall)
                            OutlinedTextField(
                                value = accName,
                                onValueChange = { accName = it },
                                label = { Text("Player name (1 to 10 chars)") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            OutlinedTextField(
                                value = accNickname,
                                onValueChange = { accNickname = it },
                                label = { Text("Nickname (1 to 10 chars)") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            OutlinedTextField(
                                value = accMessage,
                                onValueChange = { accMessage = it },
                                label = { Text("Profile bio (max 60 chars)") },
                                minLines = 2,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            ExpressivePairedFields(
                                first = { mod ->
                                    OutlinedTextField(
                                        value = accRank,
                                        onValueChange = { accRank = it.filter(Char::isDigit) },
                                        label = { Text("Rank (1 to 320)") },
                                        singleLine = true,
                                        shape = MaterialTheme.shapes.small,
                                        modifier = mod,
                                    )
                                },
                                second = { mod ->
                                    OutlinedTextField(
                                        value = accTutorialPhase,
                                        onValueChange = { accTutorialPhase = it.filter(Char::isDigit) },
                                        label = { Text("Tutorial phase (99 = done)") },
                                        singleLine = true,
                                        shape = MaterialTheme.shapes.small,
                                        modifier = mod,
                                    )
                                },
                            )
                            ExpressivePairedFields(
                                first = { mod ->
                                    OutlinedTextField(
                                        value = accGems,
                                        onValueChange = { accGems = it.filter(Char::isDigit) },
                                        label = { Text("Star Gems") },
                                        singleLine = true,
                                        shape = MaterialTheme.shapes.small,
                                        modifier = mod,
                                    )
                                },
                                second = { mod ->
                                    OutlinedTextField(
                                        value = accGold,
                                        onValueChange = { accGold = it.filter(Char::isDigit) },
                                        label = { Text("Gold") },
                                        singleLine = true,
                                        shape = MaterialTheme.shapes.small,
                                        modifier = mod,
                                    )
                                },
                            )
                            ExpressivePairedFields(
                                first = { mod ->
                                    OutlinedTextField(
                                        value = accCardExp,
                                        onValueChange = { accCardExp = it.filter(Char::isDigit) },
                                        label = { Text("Card EXP") },
                                        singleLine = true,
                                        shape = MaterialTheme.shapes.small,
                                        modifier = mod,
                                    )
                                },
                                second = { mod ->
                                    OutlinedTextField(
                                        value = accMemberCoins,
                                        onValueChange = { accMemberCoins = it.filter(Char::isDigit) },
                                        label = { Text("Member Coins") },
                                        singleLine = true,
                                        shape = MaterialTheme.shapes.small,
                                        modifier = mod,
                                    )
                                },
                            )
                            ExpressivePairedFields(
                                first = { mod ->
                                    OutlinedTextField(
                                        value = accBonusLp,
                                        onValueChange = { accBonusLp = it.filter(Char::isDigit) },
                                        label = { Text("Bonus LP") },
                                        singleLine = true,
                                        shape = MaterialTheme.shapes.small,
                                        modifier = mod,
                                    )
                                },
                                second = { mod ->
                                    OutlinedTextField(
                                        value = accAp,
                                        onValueChange = { accAp = it.filter(Char::isDigit) },
                                        label = { Text("Training AP") },
                                        singleLine = true,
                                        shape = MaterialTheme.shapes.small,
                                        modifier = mod,
                                    )
                                },
                            )
                            ExpressiveActionWrap {
                                Button(
                                    onClick = {
                                        val original = d.getJSONObject("profile")
                                        val req = JSONObject().put("method", "update_account_profile").put("user_id", detailUid)
                                        fun change(key: String, value: Any) {
                                            if (original.optString(key) != value.toString()) req.put(key, value)
                                        }
                                        change("name", accName.trim())
                                        change("nickname", accNickname.trim())
                                        change("message", accMessage.trim())
                                        change("rank", accRank.toInt())
                                        change("tutorial_phase", accTutorialPhase.toInt())
                                        change("free_sns_coin", accGems.toInt())
                                        change("game_money", accGold.toInt())
                                        change("card_exp", accCardExp.toInt())
                                        change("subscription_coin", accMemberCoins.toInt())
                                        change("live_point_broken", accBonusLp.toInt())
                                        change("activity_point_count", accAp.toInt())
                                        execControl(req) {
                                            infoMsg = "Saved profile for account #$detailUid."
                                            loadCurrentSection()
                                        }
                                    },
                                    enabled = !busy && accName.isNotBlank() && accNickname.isNotBlank() &&
                                        accRank.toIntOrNull() in 1..320 && accTutorialPhase.toIntOrNull() in 1..99 &&
                                        listOf(accGems, accGold, accCardExp, accMemberCoins, accBonusLp, accAp).all { it.toIntOrNull() != null },
                                ) {
                                    Text("Save Profile", maxLines = 1)
                                }
                                FilledTonalButton(
                                    onClick = {
                                        execControl(
                                            JSONObject()
                                                .put("method", "refill_account_stamina")
                                                .put("user_id", detailUid)
                                        ) {
                                            infoMsg = "Refilled natural LP and AP for account #$detailUid."
                                            loadAccountDetail(detailUid)
                                        }
                                    },
                                    enabled = !busy,
                                ) {
                                    Text("Refill LP & AP", maxLines = 1)
                                }
                                OutlinedButton(
                                    onClick = {
                                        execControl(
                                            JSONObject()
                                                .put("method", "update_account_profile")
                                                .put("user_id", detailUid)
                                                .put("tutorial_phase", 99)
                                        ) {
                                            infoMsg = "Completed tutorial for account #$detailUid."
                                            loadAccountDetail(detailUid)
                                        }
                                    },
                                    enabled = !busy,
                                ) {
                                    Text("Complete Tutorial", maxLines = 1)
                                }
                            }

                            }
                            if (detailPage == "Pass") {
                            HorizontalDivider()
                            Text("All Stars Pass Subscription", style = MaterialTheme.typography.titleSmall)
                            if (sub != null) {
                                ManageInfoRow("Active", formatBool(sub.optBoolean("active", false)))
                                ManageInfoRow("Tier", sub.optString("tier_name", "None"))
                                ManageInfoRow("Continue count", sub.optInt("continue_count", 0).toString())
                                ManageInfoRow("Started", formatUnixTs(sub.optLong("start_date", 0)))
                                ManageInfoRow("Expires", formatUnixTs(sub.optLong("expire_date", 0)))
                                ManageInfoRow("Auto renew", formatBool(sub.optBoolean("is_auto_renew", false)))
                            }
                            OutlinedTextField(
                                value = accSubMonths,
                                onValueChange = { accSubMonths = it.filter(Char::isDigit) },
                                label = { Text("Months (30 days each, 0 revokes)") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            ExpressiveToggleRow(
                                title = "Auto renew tag",
                                subtitle = "Mark the pass as automatically renewing in the game UI.",
                                checked = accAutoRenew,
                                onCheckedChange = { accAutoRenew = it },
                            )
                            ExpressiveToggleRow(
                                title = "Deliver Veteran Bonuses",
                                subtitle = "Send monthly veteran reward presents when extending the pass.",
                                checked = accDeliverVeteran,
                                onCheckedChange = { accDeliverVeteran = it },
                            )
                            ExpressiveActionWrap {
                                Button(
                                    onClick = {
                                        val months = accSubMonths.toIntOrNull()?.coerceAtLeast(0) ?: 1
                                        execControl(
                                            JSONObject()
                                                .put("method", "set_account_subscription")
                                                .put("user_id", detailUid)
                                                .put("months", months)
                                                .put("auto_renew", accAutoRenew),
                                            if (months == 0) "Revoke the All Stars Pass for #$detailUid?" else null,
                                        ) {
                                            infoMsg = if (months <= 0) "Revoked All Stars Pass for #$detailUid." else "Set ${months}-month All Stars Pass for #$detailUid."
                                            loadAccountDetail(detailUid)
                                        }
                                    },
                                    enabled = !busy && accSubMonths.toIntOrNull() in 0..120,
                                ) {
                                    Text(if ((accSubMonths.toIntOrNull() ?: 0) <= 0) "Revoke Pass" else "Set Pass", maxLines = 1)
                                }
                                FilledTonalButton(
                                    onClick = {
                                        val months = (accSubMonths.toIntOrNull() ?: 1).coerceAtLeast(1)
                                        execControl(
                                            JSONObject()
                                                .put("method", "extend_account_subscription")
                                                .put("user_id", detailUid)
                                                .put("months", months)
                                                .put("deliver_veteran_bonuses", accDeliverVeteran)
                                        ) {
                                            infoMsg = "Extended All Stars Pass for #$detailUid by $months month(s)."
                                            loadAccountDetail(detailUid)
                                        }
                                    },
                                    enabled = !busy && accSubMonths.toIntOrNull() in 1..120,
                                ) {
                                    Text("Extend Pass", maxLines = 1)
                                }
                            }

                            }
                            if (detailPage == "Moderation") {
                            HorizontalDivider()
                            Text("Moderation & Cautions", style = MaterialTheme.typography.titleSmall)
                            val activeBan = d.optJSONObject("active_ban")
                            if (activeBan != null) {
                                Text(
                                    text = "Active ban: ${activeBan.optString("title", "Suspended")} | ${activeBan.optString("reason", "")} | expires ${formatUnixTs(activeBan.optLong("expires_at", 0))}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.error,
                                )
                            } else {
                                Text(
                                    text = "No active full account ban.",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            val cautions = jsonList(d, "cautions")
                            cautions.forEach { caution ->
                                val bid = caution.optLong("ban_id", 0)
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = "Caution #$bid: ${caution.optString("title", caution.optString("ban_kind", "Warning"))}",
                                            style = MaterialTheme.typography.bodySmall,
                                        )
                                        Text(
                                            text = caution.optString("reason", ""),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    OutlinedButton(
                                        onClick = {
                                            execControl(
                                                JSONObject()
                                                    .put("method", "mark_caution_read")
                                                    .put("user_id", detailUid)
                                                    .put("ban_id", bid)
                                            ) {
                                                infoMsg = "Marked caution #$bid as read."
                                                loadAccountDetail(detailUid)
                                            }
                                        },
                                        enabled = !busy,
                                    ) {
                                        Text("Mark Read", maxLines = 1)
                                    }
                                }
                            }
                            val banHistory = jsonList(d, "ban_history")
                            if (banHistory.isNotEmpty()) {
                                Text("Ban history", style = MaterialTheme.typography.labelLarge)
                                ManageRows(banHistory) { _, ban ->
                                    Text(
                                        text = "#${ban.optLong("ban_id", 0)} ${ban.optString("ban_kind", "full")} | ${ban.optString("title", "")} | ${ban.optString("reason", "")} | expires ${formatUnixTs(ban.optLong("expires_at", 0))}",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                            Text("Create Ban or Caution", style = MaterialTheme.typography.labelLarge)
                            ExpressiveActionWrap {
                                listOf("full" to "Full Ban", "warning" to "Warning", "scene_restriction" to "Scene Restriction").forEach { (kind, label) ->
                                    ExpressiveFilterChip(
                                        label = label,
                                        selected = accBanKind == kind,
                                        onClick = { accBanKind = kind },
                                    )
                                }
                            }
                            OutlinedTextField(
                                value = accBanDuration,
                                onValueChange = { accBanDuration = it },
                                label = { Text("Duration (permanent, 30m, 1h, 24h, 7d, 30d)") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            ExpressiveActionWrap {
                                listOf("permanent", "1h", "24h", "7d", "30d").forEach { preset ->
                                    ExpressiveFilterChip(
                                        label = preset,
                                        selected = accBanDuration == preset,
                                        onClick = { accBanDuration = preset },
                                    )
                                }
                            }
                            OutlinedTextField(
                                value = accBanTitle,
                                onValueChange = { accBanTitle = it },
                                label = { Text("Ban or caution title (optional)") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            OutlinedTextField(
                                value = accBanReason,
                                onValueChange = { accBanReason = it },
                                label = { Text("Reason shown to player (optional)") },
                                minLines = 2,
                                shape = MaterialTheme.shapes.small,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Button(
                                onClick = {
                                    val req = JSONObject().apply {
                                        put("method", "create_account_ban")
                                        put("user_id", detailUid)
                                        put("ban_kind", accBanKind)
                                        put("title", accBanTitle.trim())
                                        put("reason", accBanReason.trim())
                                        put("duration", accBanDuration.trim().ifEmpty { "permanent" })
                                    }
                                    execControl(req, "Apply ${accBanKind.replace('_', ' ')} to account #$detailUid?") {
                                        infoMsg = "Created ${accBanKind.replace('_', ' ')} for account #$detailUid."
                                        accBanTitle = ""
                                        accBanReason = ""
                                        loadCurrentSection()
                                    }
                                },
                                enabled = !busy,
                            ) {
                                Text("Create Ban or Caution", maxLines = 1)
                            }

                            }
                            if (detailPage == "Presents") {
                            PresentEditor(detailUid, busy) { request ->
                                execControl(request) {
                                    infoMsg = "Sent a present to #$detailUid."
                                    loadAccountDetail(detailUid)
                                }
                            }
                            HorizontalDivider()
                            Text("Present Box (${d.optInt("present_count", 0)})", style = MaterialTheme.typography.titleSmall)
                            val presents = jsonList(d, "presents")
                            if (presents.isEmpty()) {
                                Text("No presents in this account's Present Box.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            } else {
                                ManageRows(presents, "Present title or ID") { _, present ->
                                    val pid = present.optLong("present_id", 0)
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = "#$pid ${present.optString("title", "Present")}",
                                                style = MaterialTheme.typography.bodySmall,
                                            )
                                            Text(
                                                text = "Type ${present.optInt("content_type", 0)} | ID ${present.optInt("content_id", 0)} | Amount ${present.optInt("content_amount", 0)}",
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                        OutlinedButton(
                                            onClick = {
                                                val ids = JSONArray().put(pid)
                                                execControl(
                                                    JSONObject()
                                                        .put("method", "remove_presents")
                                                        .put("user_id", detailUid)
                                                        .put("present_ids", ids),
                                                    "Remove present #$pid from account #$detailUid?",
                                                ) { res ->
                                                    infoMsg = "Removed ${res?.optInt("removed_count", 0)} present(s) from #$detailUid."
                                                    loadAccountDetail(detailUid)
                                                }
                                            },
                                            enabled = !busy,
                                        ) {
                                            Text("Remove", maxLines = 1)
                                        }
                                    }
                                }
                            }
                            }
                            if (detailPage == "History") {
                            HorizontalDivider()
                            Text("Devices, Receipts & Audit", style = MaterialTheme.typography.titleSmall)
                            val devices = jsonList(d, "devices")
                            if (devices.isEmpty()) {
                                Text("No device history recorded.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            } else {
                                devices.forEach { dev ->
                                    Text(
                                        text = "${dev.optString("device_name", "Device")} | IP ${dev.optString("last_ip", "")} | seen ${formatUnixTs(dev.optLong("last_seen_at", 0))}",
                                        style = MaterialTheme.typography.bodySmall,
                                        fontFamily = FontFamily.Monospace,
                                    )
                                }
                            }
                            val receipts = jsonList(d, "receipts")
                            if (receipts.isNotEmpty()) {
                                ManageRows(receipts, "Find a receipt") { _, rec ->
                                    Text(
                                        text = "${rec.optString("title", "Receipt")} | ${rec.optInt("payment_amount", 0)} ${rec.optString("currency_label", "")} | ${rec.optString("status_label", "")} | ${rec.optString("order_id", "")}",
                                        style = MaterialTheme.typography.bodySmall,
                                        fontFamily = FontFamily.Monospace,
                                    )
                                }
                            }
                            val auditLog = jsonList(d, "audit_log")
                            if (auditLog.isNotEmpty()) {
                                Text("Recent server moderation", style = MaterialTheme.typography.labelLarge)
                                auditLog.forEach { entry ->
                                    Text(
                                        text = "${formatUnixTs(entry.optLong("ts", 0))} | ${entry.optString("actor", "")} | ${entry.optString("action", "")} | ${entry.optString("target_type", "")} ${entry.optString("target_id", "")}",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }

                            }
                            if (detailPage == "Account") {
                            HorizontalDivider()
                            Text("Export saves a copy on the server and lets you choose a file on this device. Deleting the account permanently removes its game progress.")
                            ExpressiveActionWrap {
                                OutlinedButton(
                                    onClick = {
                                        execControl(
                                            JSONObject()
                                                .put("method", "export_account")
                                                .put("user_id", detailUid)
                                        ) { res ->
                                            infoMsg = "Exported account #$detailUid to ${res?.optString("path", "backup folder")}."
                                            res?.optJSONObject("export")?.let {
                                                pendingExport = it
                                                saveExport.launch("account_$detailUid.json")
                                            }
                                        }
                                    },
                                    enabled = !busy,
                                ) {
                                    Text("Export JSON", maxLines = 1)
                                }
                                OutlinedButton(
                                    onClick = {
                                        if (accDeleteArmedId == detailUid) {
                                            execControl(
                                                JSONObject()
                                                    .put("method", "delete_account")
                                                    .put("user_id", detailUid)
                                            ) {
                                                infoMsg = "Deleted account #$detailUid."
                                                accDeleteArmedId = null
                                                selectedAccountId = null
                                                accountDetail = null
                                                loadCurrentSection()
                                            }
                                        } else {
                                            accDeleteArmedId = detailUid
                                            infoMsg = "Tap Confirm Delete Account to permanently delete #$detailUid."
                                        }
                                    },
                                    enabled = !busy,
                                    colors = ButtonDefaults.outlinedButtonColors(
                                        contentColor = MaterialTheme.colorScheme.error,
                                    ),
                                ) {
                                    Text(
                                        if (accDeleteArmedId == detailUid) "Confirm Delete Account" else "Delete Account",
                                        maxLines = 1,
                                    )
                                }
                            }
                            }
                        }
                    }
                }

                if (accountPage == "Identifier bans") ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    ExpressiveCardHeader(title = "Identifier Bans (${identifierBans.size})") {
                        OutlinedButton(onClick = { loadIdentifierBans() }, enabled = !busy) {
                            Text("Load Bans", maxLines = 1)
                        }
                    }
                    ExpressiveActionWrap {
                        listOf("ip" to "IP Address", "resemara_id" to "ReseMarA ID", "device_token" to "Device Token").forEach { (kind, label) ->
                            ExpressiveFilterChip(
                                label = label,
                                selected = idBanType == kind,
                                onClick = { idBanType = kind },
                            )
                        }
                    }
                    OutlinedTextField(
                        value = idBanValue,
                        onValueChange = { idBanValue = it },
                        label = { Text("Target value") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    ExpressivePairedFields(
                        first = { mod ->
                            OutlinedTextField(
                                value = idBanDuration,
                                onValueChange = { idBanDuration = it },
                                label = { Text("Duration") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                        second = { mod ->
                            OutlinedTextField(
                                value = idBanTitle,
                                onValueChange = { idBanTitle = it },
                                label = { Text("Title") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                    )
                    OutlinedTextField(
                        value = idBanReason,
                        onValueChange = { idBanReason = it },
                        label = { Text("Reason") },
                        minLines = 2,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    ExpressiveToggleRow(
                        title = "Allow loopback targets",
                        subtitle = "Permit banning localhost and loopback IP addresses.",
                        checked = idBanAllowLoopback,
                        onCheckedChange = { idBanAllowLoopback = it },
                    )
                    Button(
                        onClick = {
                            val req = JSONObject().apply {
                                put("method", "ban_identifier")
                                put("target_type", idBanType)
                                put("target_value", idBanValue.trim())
                                put("title", idBanTitle.trim())
                                put("reason", idBanReason.trim())
                                put("duration", idBanDuration.trim().ifEmpty { "permanent" })
                                put("allow_loopback", idBanAllowLoopback)
                            }
                            execControl(req, "Ban $idBanType ${idBanValue.trim()}?") { res ->
                                infoMsg = "Banned ${idBanType} target (ban #${res?.optLong("ban_id", 0)})."
                                idBanValue = ""
                                loadIdentifierBans()
                            }
                        },
                        enabled = !busy && idBanValue.isNotBlank(),
                    ) {
                        Text("Ban Identifier", maxLines = 1)
                    }
                    if (identifierBans.isNotEmpty()) {
                        HorizontalDivider()
                        ManageRows(identifierBans, "Find a target") { _, ban ->
                            val bid = ban.optLong("id", 0)
                            val expired = !ban.isNull("expires_at") && ban.optLong("expires_at") <= System.currentTimeMillis() / 1000
                            val active = ban.isNull("revoked_at") && !expired
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = "#$bid ${ban.optString("target_type", "")} | ${ban.optString("target_value", "")}",
                                        style = MaterialTheme.typography.bodySmall,
                                        fontFamily = FontFamily.Monospace,
                                    )
                                    Text(
                                        text = "${if (active) "Active" else if (expired) "Expired" else "Revoked"} | ${ban.optString("title", "")} | expires ${formatUnixTs(ban.optLong("expires_at", 0))}",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                                if (active) {
                                    OutlinedButton(
                                        onClick = {
                                            execControl(
                                                JSONObject()
                                                    .put("method", "unban_identifier")
                                                    .put("id", bid)
                                            ) {
                                                infoMsg = "Unbanned identifier #$bid."
                                                loadIdentifierBans()
                                            }
                                        },
                                        enabled = !busy,
                                    ) {
                                        Text("Unban", maxLines = 1)
                                    }
                                }
                            }
                        }
                    }
                }

                if (accountPage == "Receipts") ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    ExpressiveCardHeader(title = "Billing Receipts (${billingReceipts.size})") {
                        OutlinedButton(onClick = { loadBillingReceipts() }, enabled = !busy) {
                            Text("Search", maxLines = 1)
                        }
                    }
                    OutlinedTextField(
                        value = billingQuery,
                        onValueChange = { billingQuery = it },
                        label = { Text("Search order ID, SKU, title, or account ID") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    if (billingReceipts.isEmpty()) {
                        Text(
                            text = "Load receipts to inspect or search local purchase records.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        ManageRows(billingReceipts) { _, rec ->
                            Text(
                                text = "#${rec.optInt("user_id", 0)} ${rec.optString("title", "Receipt")} | ${rec.optInt("payment_amount", 0)} ${rec.optString("currency_label", "")} | ${rec.optString("status_label", "")} | ${rec.optString("order_id", "")}",
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace,
                            )
                        }
                    }
                }
            }

            ManageSection.Notices -> {
                ManagePicker(listOf("News", "Server rules", "Daily Theater"), noticePage) { noticePage = it }
                if (noticePage == "News") ExpressiveSectionCard {
                    ExpressiveCardHeader(
                        title = if (noticeEditingId != null) "Edit In-Game Notice #${noticeEditingId}" else "Publish In-Game Notice"
                    ) {
                        if (noticeEditingId != null) {
                            OutlinedButton(
                                onClick = {
                                    noticeEditingId = null
                                    noticeTitle = ""
                                    noticeBody = ""
                                },
                            ) {
                                Text("Cancel Edit", maxLines = 1)
                            }
                        }
                    }
                    ExpressiveActionWrap {
                        listOf(1 to "Team", 2 to "Scout", 3 to "Event", 4 to "Shop").forEach { (cat, lbl) ->
                            ExpressiveFilterChip(
                                label = lbl,
                                selected = noticeCategory == cat,
                                onClick = { noticeCategory = cat },
                            )
                        }
                    }
                    OutlinedTextField(
                        value = noticeTitle,
                        onValueChange = { noticeTitle = it },
                        label = { Text("Notice title") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = noticeBody,
                        onValueChange = { noticeBody = it },
                        label = { Text("Notice message") },
                        minLines = 3,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    ExpressiveToggleRow(
                        title = "Pin notice to top",
                        subtitle = "Keep this notice pinned at the top of the in-game news tab.",
                        checked = noticePinned,
                        onCheckedChange = { noticePinned = it },
                    )
                    Button(
                        onClick = {
                            val editing = noticeEditingId
                            val req = JSONObject().apply {
                                put("method", if (editing != null) "update_notice" else "create_notice")
                                if (editing != null) put("notice_id", editing)
                                put("category", noticeCategory)
                                put("title", noticeTitle.trim())
                                put("detail_text", noticeBody.trim())
                                put("is_pinned", noticePinned)
                            }
                            execControl(req) {
                                infoMsg = if (editing != null) "Updated notice #$editing." else "Published in-game notice."
                                noticeEditingId = null
                                noticeTitle = ""
                                noticeBody = ""
                                loadCurrentSection()
                            }
                        },
                        enabled = !busy && noticeTitle.isNotBlank() && noticeBody.isNotBlank(),
                    ) {
                        Text(if (noticeEditingId != null) "Update Notice" else "Publish Notice", maxLines = 1)
                    }
                }

                if (noticePage == "News") ManageRows(notices.filter { it.optLong("notice_id") != 1000L }, "Search notices", 5) { _, n ->
                    val nid = n.optLong("notice_id", 0)
                    val title = n.optString("title", "Untitled")
                    val shown = n.optBoolean("show_in_new", true)
                    val pinned = n.optBoolean("is_pinned", false)
                    val cat = n.optInt("category", 1)
                    ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                        ExpressiveCardHeader(
                            title = "#$nid  $title",
                            titleStyle = MaterialTheme.typography.titleSmall,
                        ) {
                            if (pinned) {
                                ExpressiveStatusPill(
                                    text = "Pinned",
                                    containerColor = MaterialTheme.colorScheme.primaryContainer,
                                    contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                                )
                            }
                        }
                        Text(
                            text = "${noticeCategoryName(cat)} | ${if (shown) "Visible" else "Hidden"}",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        Text(
                            text = n.optString("detail_text", ""),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        ExpressiveActionWrap {
                            OutlinedButton(
                                onClick = {
                                    noticeEditingId = nid.toInt()
                                    noticeCategory = cat.coerceIn(1, 4)
                                    noticeTitle = title
                                    noticeBody = n.optString("detail_text", "")
                                    noticePinned = pinned
                                },
                                enabled = !busy,
                            ) {
                                Text("Edit", maxLines = 1)
                            }
                            OutlinedButton(
                                onClick = {
                                    execControl(
                                        JSONObject()
                                            .put("method", "toggle_notice")
                                            .put("notice_id", nid)
                                            .put("enabled", !shown)
                                    ) {
                                        infoMsg = if (shown) "Hidden notice #$nid." else "Shown notice #$nid."
                                        loadCurrentSection()
                                    }
                                },
                                enabled = !busy,
                            ) {
                                Text(if (shown) "Hide" else "Show", maxLines = 1)
                            }
                            FilledTonalButton(
                                onClick = {
                                    execControl(
                                        JSONObject()
                                            .put("method", "delete_notice")
                                            .put("notice_id", nid),
                                        "Permanently delete notice #$nid?",
                                    ) {
                                        infoMsg = "Deleted notice #$nid."
                                        loadCurrentSection()
                                    }
                                },
                                enabled = !busy,
                                colors = ButtonDefaults.filledTonalButtonColors(
                                    containerColor = MaterialTheme.colorScheme.errorContainer,
                                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                                ),
                            ) {
                                Text("Delete", maxLines = 1)
                            }
                        }
                    }
                }

                if (noticePage == "Server rules") ExpressiveSectionCard {
                    Text("Notice Branding & Server Rules", style = MaterialTheme.typography.titleMedium)
                    val badge = noticeProfileData?.optString("badge_label", "") ?: ""
                    if (badge.isNotBlank()) {
                        ExpressiveStatusPill(
                            text = badge,
                            containerColor = MaterialTheme.colorScheme.primaryContainer,
                            contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                        )
                    }
                    OutlinedTextField(
                        value = noticeGroupName,
                        onValueChange = { noticeGroupName = it },
                        label = { Text("Server or group name") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = noticeRulesText,
                        onValueChange = { noticeRulesText = it },
                        label = { Text("Server rules") },
                        minLines = 3,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = noticeCommunityText,
                        onValueChange = { noticeCommunityText = it },
                        label = { Text("Community links and notes") },
                        minLines = 2,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    ExpressiveToggleRow(
                        title = "Show branding rules notice",
                        subtitle = "Inject the branded rules notice at the top of the in-game notice list.",
                        checked = noticeShowRules,
                        onCheckedChange = { noticeShowRules = it },
                    )
                    Button(
                        onClick = {
                            execControl(
                                JSONObject().apply {
                                    put("method", "update_notice_profile")
                                    put("group_name", noticeGroupName.trim())
                                    put("rules_text", noticeRulesText)
                                    put("community_text", noticeCommunityText)
                                    put("show_rules_notice", noticeShowRules)
                                }
                            ) { res ->
                                noticeProfileData = res
                                val p = res?.optJSONObject("profile")
                                noticeGroupName = p?.optString("group_name", "") ?: noticeGroupName
                                noticeRulesText = p?.optString("rules_text", "") ?: noticeRulesText
                                noticeCommunityText = p?.optString("community_text", "") ?: noticeCommunityText
                                noticeShowRules = p?.optBoolean("show_rules_notice", true) ?: noticeShowRules
                                infoMsg = "Saved branded notice profile."
                            }
                        },
                        enabled = !busy && noticeProfileData != null,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Save Branding Profile", maxLines = 1)
                    }
                    val effective = noticeProfileData?.optJSONObject("effective_notice")
                    if (effective != null) {
                        HorizontalDivider()
                        Text("Effective in-game notice", style = MaterialTheme.typography.labelLarge)
                        Text(
                            text = effective.optString("title", ""),
                            style = MaterialTheme.typography.titleSmall,
                        )
                        Text(
                            text = effective.optString("detail_text", ""),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }

                if (noticePage == "Daily Theater") ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    ExpressiveCardHeader(title = "Daily Theater") {
                        OutlinedButton(onClick = { loadDailyTheater() }, enabled = !busy) {
                            Text("Reload", maxLines = 1)
                        }
                    }
                    val langs = dtData?.optJSONArray("available_languages")
                    val langCodes = if (langs != null && langs.length() > 0) {
                        List(langs.length()) { langs.optString(it) }
                    } else {
                        listOf("en", "ja", "ko", "zh")
                    }
                    ExpressiveActionWrap {
                        langCodes.forEach { code ->
                            ExpressiveFilterChip(
                                label = code.uppercase(java.util.Locale.US),
                                selected = dtLang == code,
                                onClick = {
                                    if (!busy && dtLang != code) {
                                        dtLang = code
                                        dtData = null
                                        loadDailyTheater()
                                    }
                                },
                            )
                        }
                    }
                    if (dtData?.optBoolean("offline_mode", false) == true) {
                        Text(
                            text = dtData?.optString("note", "Official archive entries require the live server.") ?: "",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    val dtToday = dtData?.optJSONObject("today")
                    if (dtToday != null) {
                        Text("Today's skit", style = MaterialTheme.typography.labelLarge)
                        Text(
                            text = "#${dtToday.optInt("daily_theater_id", 0)} ${dtToday.optString("title", "")} (${dtToday.optInt("year", 0)}-${dtToday.optInt("month", 0)}-${dtToday.optInt("day", 0)})",
                            style = MaterialTheme.typography.titleSmall,
                        )
                        Text(
                            text = dtToday.optString("detail_text", ""),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    HorizontalDivider()
                    Text("Home Daily Theater Schedule", style = MaterialTheme.typography.labelLarge)
                    ExpressiveActionWrap {
                        listOf("latest" to "Latest", "rotate_daily" to "Rotate Daily", "pinned" to "Pinned").forEach { (mode, label) ->
                            ExpressiveFilterChip(
                                label = label,
                                selected = dtMode == mode,
                                onClick = { dtMode = mode },
                            )
                        }
                    }
                    if (dtMode == "pinned") {
                    ManageRows(jsonList(dtData, "archive"), "Find a skit to pin", 5) { _, skit ->
                        val id = skit.optString("daily_theater_id")
                        OutlinedButton(onClick = { dtPinnedId = id }) {
                            Text("${if (id == dtPinnedId) "Selected: " else ""}#$id ${skit.optString("title")}")
                        }
                    }
                    OutlinedTextField(
                        value = dtPinnedId,
                        onValueChange = { dtPinnedId = it.filter(Char::isDigit) },
                        label = { Text("Pinned skit ID") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    }
                    ExpressiveToggleRow(
                        title = "Prefer newest custom skit",
                        subtitle = "Use the newest enabled custom skit in Latest mode.",
                        checked = dtPreferCustom,
                        onCheckedChange = { dtPreferCustom = it },
                    )
                    ExpressiveToggleRow(
                        title = "Include official archive",
                        subtitle = "Mix official SIFAS skits with your custom skits.",
                        checked = dtIncludeOfficial,
                        onCheckedChange = { dtIncludeOfficial = it },
                    )
                    Button(
                        onClick = {
                            val req = JSONObject().apply {
                                put("method", "save_daily_theater_settings")
                                put("mode", dtMode)
                                if (dtPinnedId.isNotBlank()) {
                                    dtPinnedId.toIntOrNull()?.let { put("pinned_id", it) }
                                }
                                put("prefer_custom_latest", dtPreferCustom)
                                put("include_official", dtIncludeOfficial)
                            }
                            execControl(req) {
                                infoMsg = "Saved Daily Theater schedule."
                                loadDailyTheater()
                            }
                        },
                        enabled = !busy && dtData != null && (dtMode != "pinned" || dtPinnedId.toIntOrNull() in 1..Int.MAX_VALUE),
                    ) {
                        Text("Save Schedule", maxLines = 1)
                    }

                    val customSkits = jsonList(dtData, "custom_skits")
                    val archiveCount = dtData?.optInt("archive_count", 0) ?: 0
                    val officialCount = dtData?.optInt("official_count", 0) ?: 0
                    Text(
                        text = "Custom skits: ${customSkits.size} | Official: $officialCount | Archive entries: $archiveCount",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (customSkits.isNotEmpty()) ManageRows(customSkits, "Search custom skits", 5) { _, skit ->
                        val sid = skit.optInt("daily_theater_id", 0)
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = "#$sid ${skit.optString("title", "")}",
                                    style = MaterialTheme.typography.titleSmall,
                                )
                                Text(
                                    text = "${skit.optString("lang", "all")} | ${skit.optInt("year", 0)}-${skit.optInt("month", 0)}-${skit.optInt("day", 0)} | ${if (skit.optBoolean("enabled", true)) "Enabled" else "Disabled"}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            OutlinedButton(
                                onClick = {
                                    dtEditingId = sid
                                    dtLangCode = skit.optString("lang", "all")
                                    dtYear = skit.optInt("year", 0).toString()
                                    dtMonth = skit.optInt("month", 0).toString()
                                    dtDay = skit.optInt("day", 0).toString()
                                    dtTitle = skit.optString("title", "")
                                    dtDetail = skit.optString("detail_text", "").replace("<:dt_line_end/>", "\n").trimEnd()
                                    dtEnabled = skit.optBoolean("enabled", true)
                                },
                                enabled = !busy,
                            ) {
                                Text("Edit", maxLines = 1)
                            }
                            FilledTonalButton(
                                onClick = {
                                    execControl(
                                        JSONObject()
                                            .put("method", "delete_daily_theater_skit")
                                            .put("id", sid),
                                        "Permanently delete Daily Theater skit #$sid?",
                                    ) {
                                        infoMsg = "Deleted custom Daily Theater skit #$sid."
                                        loadDailyTheater()
                                    }
                                },
                                enabled = !busy,
                                colors = ButtonDefaults.filledTonalButtonColors(
                                    containerColor = MaterialTheme.colorScheme.errorContainer,
                                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                                ),
                            ) {
                                Text("Delete", maxLines = 1)
                            }
                        }
                    }

                    HorizontalDivider()
                    ExpressiveCardHeader(
                        title = if (dtEditingId != null) "Edit Custom Skit #${dtEditingId}" else "Compose Custom Skit"
                    ) {
                        if (dtEditingId != null) {
                            OutlinedButton(
                                onClick = {
                                    dtEditingId = null
                                    dtTitle = ""
                                    dtDetail = ""
                                    dtEnabled = true
                                },
                            ) {
                                Text("New Skit", maxLines = 1)
                            }
                        }
                    }
                    ExpressiveActionWrap {
                        listOf("all" to "All Languages", "en" to "English", "ja" to "Japanese", "ko" to "Korean", "zh" to "Chinese").forEach { (code, label) ->
                            ExpressiveFilterChip(
                                label = label,
                                selected = dtLangCode == code,
                                onClick = { dtLangCode = code },
                            )
                        }
                    }
                    OutlinedTextField(
                        value = dtTitle,
                        onValueChange = { dtTitle = it },
                        label = { Text("Skit title") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    ExpressivePairedFields(
                        first = { mod ->
                            OutlinedTextField(
                                value = dtYear,
                                onValueChange = { dtYear = it.filter(Char::isDigit) },
                                label = { Text("Year") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                        second = { mod ->
                            OutlinedTextField(
                                value = dtMonth,
                                onValueChange = { dtMonth = it.filter(Char::isDigit) },
                                label = { Text("Month") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                    )
                    OutlinedTextField(
                        value = dtDay,
                        onValueChange = { dtDay = it.filter(Char::isDigit) },
                        label = { Text("Day") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = dtDetail,
                        onValueChange = { dtDetail = it },
                        label = { Text("Dialogue, one line per speaker") },
                        minLines = 5,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text(
                        text = "Type narration directly, or choose a speaker to start a new line.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    ExpressiveToggleRow(
                        title = "Skit enabled",
                        subtitle = "Disabled skits stay saved but are excluded from rotation and archive.",
                        checked = dtEnabled,
                        onCheckedChange = { dtEnabled = it },
                    )
                    ExpressiveActionWrap {
                        OutlinedButton(
                            onClick = { dtShowSpeakers = !dtShowSpeakers },
                            enabled = !busy,
                        ) {
                            Text(if (dtShowSpeakers) "Hide Speakers" else "Show Speakers", maxLines = 1)
                        }
                        Button(
                            onClick = {
                                val editing = dtEditingId
                                val req = JSONObject().apply {
                                    put("method", if (editing != null) "update_daily_theater_skit" else "create_daily_theater_skit")
                                    if (editing != null) put("id", editing)
                                    put("lang", dtLangCode)
                                    put("year", dtYear.toInt())
                                    put("month", dtMonth.toInt())
                                    put("day", dtDay.toInt())
                                    put("title", dtTitle.trim())
                                    put("detail_text", dtDetail)
                                    put("enabled", dtEnabled)
                                }
                                execControl(req) { res ->
                                    val saved = res?.optJSONObject("skit")
                                    infoMsg = "Saved Daily Theater skit #${saved?.optInt("daily_theater_id", 0)}."
                                    dtEditingId = null
                                    dtTitle = ""
                                    dtDetail = ""
                                    loadDailyTheater()
                                }
                            },
                            enabled = !busy && dtTitle.isNotBlank() && dtDetail.isNotBlank() &&
                                dtYear.toIntOrNull() in 1..9999 && dtMonth.toIntOrNull() in 1..12 && dtDay.toIntOrNull() in 1..31,
                        ) {
                            Text(if (dtEditingId != null) "Update Skit" else "Create Skit", maxLines = 1)
                        }
                    }
                    if (dtShowSpeakers) {
                        val speakers = jsonList(dtData, "speakers")
                        Text("Tap a speaker to append their tag", style = MaterialTheme.typography.labelLarge)
                        ExpressiveActionWrap {
                            speakers.forEach { sp ->
                                val tag = sp.optString("tag", "")
                                if (tag.isNotBlank()) {
                                    ExpressiveFilterChip(
                                        label = sp.optString("name", "Speaker"),
                                        selected = false,
                                        onClick = { dtDetail = dtDetail.trimEnd().let { if (it.isEmpty()) tag else "$it\n$tag" } },
                                    )
                                }
                            }
                        }
                    }
                }
            }

            ManageSection.Events -> {
                val active = activeEvent
                val eventTarget = eventIdInput.toIntOrNull() ?: (active?.optInt("event_id", 0) ?: 0)
                ManagePicker(listOf("Live event", "Catalog", "Leaderboard", "Scouting"), eventPage) {
                    eventPage = it
                    resetTarget = null
                    forceDistribute = false
                }
                if (eventPage == "Live event") ExpressiveSectionCard {
                    Text("Live Event Control", style = MaterialTheme.typography.titleMedium)
                    if (active != null) {
                        val evId = active.optInt("event_id", 0)
                        ExpressiveStatusPill(
                            text = "${eventPhase.ifBlank { "Event" }} • #$evId",
                            containerColor = semantic.okContainer,
                            contentColor = semantic.onOkContainer,
                        )
                        val current = eventCatalog.find { it.optInt("event_id") == evId }
                        current?.let { Text(it.optString("name"), style = MaterialTheme.typography.titleMedium) }
                        ManageInfoRow("Event type", when (active.optInt("event_type")) {
                            1 -> "Story event"
                            2 -> "Exchange event"
                            else -> "Other"
                        })
                        ManageInfoRow("Starts", formatUnixTs(active.optLong("start_at", 0)))
                        ManageInfoRow("Playable until", formatUnixTs(active.optLong("expired_at", 0)))
                        ManageInfoRow("Results from", formatUnixTs(active.optLong("result_at", 0)))
                        ManageInfoRow("Ends", formatUnixTs(active.optLong("end_at", 0)))
                        ManageInfoRow("Rewards distributed", formatBool(active.optBoolean("rewards_distributed", false)))
                        if (active.optBoolean("rewards_distributed", false)) {
                            ManageInfoRow(
                                "Reward payout",
                                "${active.optInt("rewards_distributed_count", 0)} users at ${formatUnixTs(active.optLong("rewards_distributed_at", 0))}",
                            )
                        }
                        ExpressiveToggleRow(
                            title = "Event Pick-Up Scouting",
                            subtitle = "Expose the time-limited event Scouting banner in the gacha menu.",
                            checked = active.optBoolean("enable_event_gacha", true),
                            enabled = !busy,
                            onCheckedChange = { enabled ->
                                execControl(
                                    JSONObject()
                                        .put("method", "toggle_active_event_gacha")
                                        .put("enabled", enabled)
                                ) {
                                    infoMsg = if (enabled) "Enabled Event Pick-Up Scouting." else "Disabled Event Pick-Up Scouting."
                                    loadCurrentSection()
                                }
                            },
                        )
                        ExpressiveToggleRow(
                            title = "Force payout if event is still live",
                            subtitle = "Pay ranking rewards early even before the event tally phase.",
                            checked = forceDistribute,
                            enabled = !busy && !active.optBoolean("rewards_distributed"),
                            onCheckedChange = { forceDistribute = it },
                        )
                        ExpressiveActionWrap {
                            Button(
                                onClick = {
                                    execControl(
                                        JSONObject()
                                            .put("method", "distribute_event_rewards")
                                            .put("force_if_live", forceDistribute),
                                        if (forceDistribute) "Send rewards for event #$evId before rankings are final?"
                                        else "Send ranking rewards for event #$evId?",
                                    ) { res ->
                                        val summary = res?.optJSONObject("summary")
                                        infoMsg = if (res?.optBoolean("distributed", false) == true) {
                                            "Distributed event rewards to ${summary?.optInt("rewarded_users", 0) ?: 0} users (${summary?.optInt("total_presents_sent", 0) ?: 0} presents)."
                                        } else {
                                            res?.optString("reason", "No rewards distributed.")
                                        }
                                        loadCurrentSection()
                                    }
                                },
                                enabled = !busy && !active.optBoolean("rewards_distributed") && (eventPhase != "Live" || forceDistribute),
                            ) {
                                Text("Distribute Rewards", maxLines = 1)
                            }
                            OutlinedButton(
                                onClick = {
                                    leaderboardEventId = evId.toString()
                                    leaderboardData = null
                                    eventPage = "Leaderboard"
                                },
                                enabled = !busy,
                            ) {
                                Text("View leaderboard")
                            }
                            FilledTonalButton(
                                onClick = {
                                    execControl(JSONObject().put("method", "stop_event"), "Stop event #$evId for all players?") {
                                        infoMsg = "Stopped active event."
                                        resetTarget = null
                                        leaderboardEventId = ""
                                        loadCurrentSection()
                                    }
                                },
                                enabled = !busy,
                                colors = ButtonDefaults.filledTonalButtonColors(
                                    containerColor = MaterialTheme.colorScheme.errorContainer,
                                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                                ),
                            ) {
                                Text("Stop Active Event", maxLines = 1)
                            }
                        }
                    } else {
                        Text(
                            text = "No event currently active.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }

                    HorizontalDivider()
                    OutlinedButton(onClick = { eventPage = "Catalog" }) { Text("Choose an event") }
                    eventCatalog.find { it.optInt("event_id") == eventIdInput.toIntOrNull() }?.let {
                        Text(it.optString("name"), style = MaterialTheme.typography.titleMedium)
                    }
                    val preset = durations.find { it.optString("key") == durationPreset }
                    ExpressiveActionWrap {
                        durations.forEach { option ->
                            val key = option.optString("key")
                            ExpressiveFilterChip(label = option.optString("label"), selected = key == durationPreset, onClick = { durationPreset = key })
                        }
                        ExpressiveFilterChip(label = "Custom", selected = preset == null, onClick = { durationPreset = "" })
                    }
                    Text(preset?.optString("detail") ?: "Choose 1 to 30 live days, followed by 2 days of results.")
                    ExpressivePairedFields(
                        firstWeight = 1.4f,
                        secondWeight = 0.8f,
                        first = { mod ->
                            OutlinedTextField(
                                value = eventIdInput,
                                onValueChange = { eventIdInput = it.filter(Char::isDigit); resetTarget = null },
                                label = { Text("Event Master ID") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                        second = { mod ->
                            if (preset == null) OutlinedTextField(
                                value = eventDaysInput,
                                onValueChange = { eventDaysInput = it.filter(Char::isDigit) },
                                label = { Text("Days") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                    )
                    ExpressiveActionWrap {
                        Button(
                            onClick = {
                                val eid = eventIdInput.toIntOrNull() ?: return@Button
                                val days = eventDaysInput.toLongOrNull()?.coerceIn(1, 30) ?: 7
                                execControl(
                                    JSONObject()
                                        .put("method", "start_event")
                                        .put("event_id", eid)
                                        .apply {
                                            if (preset == null) put("duration_days", days)
                                            else put("duration_preset", durationPreset)
                                        }
                                ) { d ->
                                    infoMsg = "Started event #$eid: ${d?.optString("name", "")}."
                                    leaderboardEventId = eid.toString()
                                    loadCurrentSection()
                                }
                            },
                            enabled = !busy && active == null && eventIdInput.toIntOrNull() in 1..Int.MAX_VALUE &&
                                (preset != null || eventDaysInput.toIntOrNull() in 1..30) && eventCatalog.isNotEmpty(),
                        ) {
                            Text("Start Event", maxLines = 1)
                        }
                        OutlinedButton(
                            onClick = {
                                resetTarget = eventTarget
                            },
                            enabled = !busy && eventTarget > 0 && (eventIdInput.isBlank() || eventIdInput.toIntOrNull() != null),
                        ) {
                            Text("Reset progress #$eventTarget")
                        }
                    }
                    if (active != null) Text("Stop the current event before starting another.", style = MaterialTheme.typography.bodySmall)
                    resetTarget?.let { id ->
                        androidx.compose.material3.AlertDialog(
                            onDismissRequest = { resetTarget = null },
                            title = { Text("Reset event #$id?") },
                            text = { Text("This removes all participant progress and rankings for this event and clears its reward payout status.") },
                            dismissButton = { OutlinedButton(onClick = { resetTarget = null }) { Text("Cancel") } },
                            confirmButton = {
                                Button(onClick = {
                                    resetTarget = null
                                    execControl(JSONObject().put("method", "reset_event_progress").put("event_id", id)) { res ->
                                        infoMsg = "Reset event #$id for ${res?.optInt("removed")} participants."
                                        loadCurrentSection()
                                    }
                                }) { Text("Reset progress") }
                            },
                        )
                    }
                }

                if (eventPage == "Catalog") ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    ExpressiveCardHeader(title = "Event Catalog (${eventCatalog.size})") {
                        OutlinedButton(onClick = { loadCurrentSection() }, enabled = !busy) {
                            Text("Reload", maxLines = 1)
                        }
                    }
                    if (eventCatalog.isEmpty()) {
                        Text(
                            text = if (isClient) {
                                "No event catalog returned by the paired PC server. Make sure desktop idolfestive is rebuilt and running, then tap Reload."
                            } else {
                                "No event catalog loaded. Import masterdata and server init JSONs in Settings (or start the Standalone Server), then tap Reload."
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        ManageRows(eventCatalog, "Event name, member or ID") { _, ev ->
                            val id = ev.optInt("event_id", 0)
                            val typeLabel = when (ev.optInt("event_type", 0)) {
                                1 -> "Story Event"
                                2 -> "Exchange Event"
                                else -> "Event"
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = "#$id ${ev.optString("name", "Event #$id")}",
                                        style = MaterialTheme.typography.titleSmall,
                                    )
                                    Text(
                                        text = "$typeLabel | ${ev.optInt("reward_count")} rewards | ${ev.optInt("competition_songs")} songs | ${ev.optInt("trade_product_count")} shop items",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    ev.optJSONArray("featured_members")?.let { names ->
                                        Text(List(names.length()) { names.optString(it) }.joinToString(", "), style = MaterialTheme.typography.bodySmall)
                                    }
                                }
                                OutlinedButton(
                                    onClick = {
                                        eventIdInput = id.toString()
                                        leaderboardEventId = id.toString()
                                        leaderboardData = null
                                        eventPage = "Live event"
                                    },
                                    enabled = !busy,
                                ) {
                                    Text("Select", maxLines = 1)
                                }
                            }
                        }
                    }
                }

                if (eventPage == "Leaderboard") ExpressiveSectionCard {
                    Text("Event Leaderboard", style = MaterialTheme.typography.titleMedium)
                    ExpressivePairedFields(
                        firstWeight = 1.4f,
                        secondWeight = 0.8f,
                        first = { mod ->
                            OutlinedTextField(
                                value = leaderboardEventId,
                                onValueChange = { leaderboardEventId = it.filter(Char::isDigit); leaderboardData = null },
                                label = { Text("Event Master ID") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                        second = { mod ->
                            OutlinedTextField(
                                value = leaderboardLimit,
                                onValueChange = { leaderboardLimit = it.filter(Char::isDigit); leaderboardData = null },
                                label = { Text("Limit") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                    )
                    ExpressiveToggleRow(
                        title = "Sort by Voltage",
                        subtitle = "Rank players by Voltage Points instead of Event Points.",
                        checked = leaderboardSortVoltage,
                        enabled = !busy,
                        onCheckedChange = { leaderboardSortVoltage = it; leaderboardData = null },
                    )
                    Button(
                        onClick = {
                            val eid = leaderboardEventId.toIntOrNull() ?: return@Button
                            val lim = leaderboardLimit.toIntOrNull()?.coerceIn(1, 500) ?: 100
                            execControl(
                                JSONObject()
                                    .put("method", "get_event_leaderboard")
                                    .put("event_id", eid)
                                    .put("sort_by_voltage", leaderboardSortVoltage)
                                    .put("limit", lim)
                            ) { d ->
                                if (eid == leaderboardEventId.toIntOrNull() && lim == leaderboardLimit.toIntOrNull()) leaderboardData = d
                            }
                        },
                        enabled = !busy && leaderboardEventId.toIntOrNull() in 1..Int.MAX_VALUE && leaderboardLimit.toIntOrNull() in 1..500,
                    ) {
                        Text("Load Leaderboard", maxLines = 1)
                    }
                    val lb = leaderboardData
                    if (lb != null) {
                        HorizontalDivider()
                        Text(
                            text = "#${lb.optInt("event_id", 0)} ${lb.optString("event_name", "")} | ${lb.optInt("participant_count", 0)} participants | showing ${lb.optInt("count", 0)}",
                            style = MaterialTheme.typography.titleSmall,
                        )
                        val entries = jsonList(lb, "entries")
                        if (entries.isEmpty()) {
                            Text("No players have recorded progress for this event yet.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        } else {
                            ManageRows(entries, pageSize = 20) { index, row ->
                                Text(
                                    text = "${index + 1}. ${row.optString("player_name", "Player")} (#${row.optInt("user_id", 0)}) | Event ${row.optInt("event_point", 0)} | Voltage ${row.optInt("voltage_point", 0)} | Rank ${row.optInt("player_rank", 0)}",
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                )
                            }
                        }
                    }
                }

                if (eventPage == "Scouting") ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    Text("Custom Scouting Banners (${customBanners.size})", style = MaterialTheme.typography.titleMedium)
                    if (customBanners.isEmpty()) {
                        Text(
                            text = "No custom Scouting banners saved yet.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        ManageRows(customBanners, "Find a banner", 4) { _, b ->
                            val gid = b.optInt("gacha_master_id", 0)
                            val title = b.optString("title", "Banner #$gid")
                            val enabled = b.optBoolean("enabled", false)
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(title, style = MaterialTheme.typography.titleSmall)
                                    Text("Featured: ${b.optJSONArray("featured_card_ids")?.join(", ")}", style = MaterialTheme.typography.bodySmall)
                                    Text(
                                        text = "Master ID: $gid | ${b.optString("banner_kind", "pickup")} | Asset ${b.optString("banner_image_asset", "@_c")}",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    Text(
                                        text = "${formatUnixTs(b.optLong("start_at", 0))} to ${formatUnixTs(b.optLong("end_at", 0))}",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                                Column(horizontalAlignment = Alignment.End) {
                                    Switch(
                                        checked = enabled,
                                        enabled = !busy,
                                        onCheckedChange = { next ->
                                            execControl(
                                                JSONObject()
                                                    .put("method", "toggle_gacha_banner")
                                                    .put("gacha_master_id", gid)
                                                    .put("enabled", next)
                                            ) {
                                                infoMsg = "Updated banner #$gid."
                                                loadCurrentSection()
                                            }
                                        },
                                    )
                                    OutlinedButton(onClick = { fillBanner(b, true) }, enabled = !busy) { Text("Edit") }
                                    OutlinedButton(
                                        onClick = {
                                            execControl(
                                                JSONObject()
                                                    .put("method", "delete_gacha_banner")
                                                    .put("gacha_master_id", gid),
                                                "Permanently delete $title (#$gid)?",
                                            ) {
                                                if (bannerMasterId == gid.toString()) fillBanner(JSONObject(), false)
                                                infoMsg = "Deleted custom banner #$gid."
                                                loadCurrentSection()
                                            }
                                        },
                                        enabled = !busy,
                                        colors = ButtonDefaults.outlinedButtonColors(
                                            contentColor = MaterialTheme.colorScheme.error,
                                        ),
                                    ) {
                                        Text("Delete", maxLines = 1)
                                    }
                                }
                            }
                        }
                    }
                    HorizontalDivider()
                    Text(if (editingBanner == null) "New scouting banner" else "Edit banner #$bannerMasterId", style = MaterialTheme.typography.titleMedium)
                    if (editingBanner != null) OutlinedButton(onClick = { fillBanner(JSONObject(), false) }) { Text("Cancel edit") }
                    ExpressiveActionWrap {
                        bannerPresets.forEach { preset ->
                            ExpressiveFilterChip(
                                label = preset.optString("title"),
                                selected = bannerTitle == preset.optString("title"),
                                onClick = { fillBanner(preset, false) },
                            )
                        }
                    }
                    OutlinedTextField(
                        value = bannerTitle,
                        onValueChange = { bannerTitle = it },
                        label = { Text("Banner title") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    ExpressiveActionWrap {
                        listOf("pickup" to "Pick-Up", "fes" to "Festival", "party" to "Party", "custom" to "Custom").forEach { (kind, label) ->
                            ExpressiveFilterChip(
                                label = label,
                                selected = bannerKind == kind,
                                onClick = { bannerKind = kind },
                            )
                        }
                    }
                    OutlinedTextField(
                        value = bannerAsset,
                        onValueChange = { bannerAsset = it },
                        label = { Text("Verified banner image asset") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = bannerFeaturedIds,
                        onValueChange = { bannerFeaturedIds = it },
                        label = { Text("Featured card IDs (comma separated)") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = bannerDays,
                        onValueChange = { bannerDays = it.filter(Char::isDigit) },
                        label = { Text("Days from now (1 to 365)") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    if (editingBanner != null) Text("Leave the duration blank to keep the current dates.")
                    ExpressiveToggleRow(
                        title = "Banner enabled",
                        subtitle = "Make this custom Scouting banner active in the gacha menu.",
                        checked = bannerEnabled,
                        onCheckedChange = { bannerEnabled = it },
                    )
                    val cardIds = bannerFeaturedIds.split(',', ' ', ';').filter(String::isNotBlank)
                    val validCards = cardIds.isNotEmpty() && cardIds.all { it.toIntOrNull() in 1..Int.MAX_VALUE }
                    if (bannerFeaturedIds.isNotBlank() && !validCards) Text("Use positive card IDs separated by commas.", color = MaterialTheme.colorScheme.error)
                    Button(
                        onClick = {
                            val ids = cardIds.map(String::toInt).distinct()
                            val req = JSONObject().apply {
                                put("method", "upsert_gacha_banner")
                                put("gacha_master_id", bannerMasterId.toIntOrNull() ?: 0)
                                put("title", bannerTitle.trim())
                                put("banner_kind", bannerKind)
                                put("banner_image_asset", bannerAsset.trim().ifEmpty { "@_c" })
                                put("featured_card_ids", JSONArray().apply { ids.forEach { put(it) } })
                                if (bannerDays.isBlank()) {
                                    put("start_at", editingBanner?.optLong("start_at"))
                                    put("end_at", editingBanner?.optLong("end_at"))
                                } else put("duration_days", bannerDays.toInt())
                                put("enabled", bannerEnabled)
                            }
                            execControl(req) { res ->
                                val saved = res?.optJSONObject("banner")
                                infoMsg = "Saved custom Scouting banner #${saved?.optInt("gacha_master_id", 0)}."
                                fillBanner(JSONObject(), false)
                                loadCurrentSection()
                            }
                        },
                        enabled = !busy && bannerTitle.isNotBlank() && validCards &&
                            (bannerDays.toIntOrNull() in 1..365 || (editingBanner != null && bannerDays.isBlank())),
                    ) {
                        Text("Save Scouting Banner", maxLines = 1)
                    }
                }
            }

            ManageSection.Config -> {
                val isLocalCdn = cdnServer.equals("idolfestive", ignoreCase = true) ||
                    cdnServer.equals("idolfestive_tls", ignoreCase = true)

                ExpressiveSectionCard {
                    Text("Asset CDN Provider", style = MaterialTheme.typography.titleMedium)
                    ExpressiveBinaryGroup(
                        leftLabel = "Local Archive",
                        rightLabel = "CDN Provider",
                        leftSelected = isLocalCdn,
                        onSelectLeft = {
                            cdnServer = "idolfestive"
                            cdnPartial = "mapped_file"
                        },
                        onSelectRight = {
                            cdnServer = cdnFallbackUrl.ifBlank { DEFAULT_CDN }
                            cdnPartial = "range_request"
                        },
                    )
                    if (!isLocalCdn) {
                        OutlinedTextField(
                            value = cdnServer,
                            onValueChange = { cdnServer = it },
                            label = { Text("CDN Provider URL") },
                            placeholder = { Text("https://example.com/static/") },
                            singleLine = true,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                    OutlinedTextField(
                        value = localCdnPath,
                        onValueChange = { localCdnPath = it },
                        label = { Text("Local CDN archive path (optional)") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text("Partial Pack Capability", style = MaterialTheme.typography.labelLarge)
                    ExpressiveActionWrap {
                        listOf("mapped_file" to "Mapped File", "range_request" to "Range Request", "nothing" to "Full Pack").forEach { (k, l) ->
                            ExpressiveFilterChip(
                                label = l,
                                selected = cdnPartial == k,
                                onClick = { cdnPartial = k },
                            )
                        }
                    }
                    ExpressiveToggleRow(
                        title = "Missing-asset failsafe CDN",
                        subtitle = "Proxy missing local files to the fallback CDN URL.",
                        checked = cdnFallbackEnabled,
                        onCheckedChange = { cdnFallbackEnabled = it },
                    )
                    if (cdnFallbackEnabled) {
                        OutlinedTextField(
                            value = cdnFallbackUrl,
                            onValueChange = { cdnFallbackUrl = it },
                            label = { Text("Fallback CDN URL") },
                            singleLine = true,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }

                ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    Text("Gameplay & Server Notice", style = MaterialTheme.typography.titleMedium)
                    ExpressivePairedFields(
                        first = { mod ->
                            OutlinedTextField(
                                value = timezoneInput,
                                onValueChange = { timezoneInput = it },
                                label = { Text("Timezone (IANA)") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                        second = { mod ->
                            OutlinedTextField(
                                value = maintenanceUrl,
                                onValueChange = { maintenanceUrl = it },
                                label = { Text("Maintenance URL") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                    )
                    ExpressivePairedFields(
                        first = { mod ->
                            OutlinedTextField(
                                value = tapBondGain,
                                onValueChange = { tapBondGain = it.filter(Char::isDigit) },
                                label = { Text("Tap Bond Gain") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                        second = { mod ->
                            OutlinedTextField(
                                value = missionMultiplier,
                                onValueChange = { missionMultiplier = it.filter(Char::isDigit) },
                                label = { Text("Mission Mult.") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                    )
                    Text("Resource Economy Mode", style = MaterialTheme.typography.labelLarge)
                    ExpressiveActionWrap {
                        listOf("comfortable" to "Comfortable", "free" to "Free", "original" to "Original").forEach { (mode, label) ->
                            ExpressiveFilterChip(
                                label = label,
                                selected = resourceConfigType == mode,
                                onClick = { resourceConfigType = mode },
                            )
                        }
                    }
                    Text("Auto Judge Type", style = MaterialTheme.typography.labelLarge)
                    ExpressiveActionWrap {
                        listOf(1 to "None", 10 to "Miss", 12 to "Bad", 14 to "Good", 20 to "Great", 30 to "Perfect").forEach { (value, label) ->
                            ExpressiveFilterChip(
                                label = label,
                                selected = autoJudgeType == value,
                                onClick = { autoJudgeType = value },
                            )
                        }
                    }
                    ExpressiveToggleRow(
                        title = "Tutorial enabled",
                        subtitle = "Run the introductory tutorial for newly created accounts.",
                        checked = tutorialEnabled,
                        onCheckedChange = { tutorialEnabled = it },
                    )
                    Text("All Stars Pass Mode", style = MaterialTheme.typography.labelLarge)
                    ExpressiveActionWrap {
                        ExpressiveFilterChip(
                            label = "Free Auto",
                            selected = subscriptionMode == "free_auto",
                            onClick = { subscriptionMode = "free_auto" },
                        )
                        ExpressiveFilterChip(
                            label = "In-Game Exchange",
                            selected = subscriptionMode == "in_game_exchange",
                            onClick = { subscriptionMode = "in_game_exchange" },
                        )
                    }
                    ExpressivePairedFields(
                        first = { mod ->
                            OutlinedTextField(
                                value = subGoldPrice,
                                onValueChange = { subGoldPrice = it.filter(Char::isDigit) },
                                label = { Text("Pass Gold Price") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                        second = { mod ->
                            OutlinedTextField(
                                value = subCoinPrice,
                                onValueChange = { subCoinPrice = it.filter(Char::isDigit) },
                                label = { Text("Pass Coin Price") },
                                singleLine = true,
                                shape = MaterialTheme.shapes.small,
                                modifier = mod,
                            )
                        },
                    )
                    OutlinedTextField(
                        value = crashRetentionDays,
                        onValueChange = { crashRetentionDays = it.filter(Char::isDigit) },
                        label = { Text("Crash report retention (days)") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text("Local Telemetry Policy", style = MaterialTheme.typography.labelLarge)
                    ExpressiveActionWrap {
                        ExpressiveFilterChip(
                            label = "Sink (No Storage)",
                            selected = telemetryMode == "sink",
                            onClick = { telemetryMode = "sink" },
                        )
                        ExpressiveFilterChip(
                            label = "Collect Locally",
                            selected = telemetryMode == "collect",
                            onClick = { telemetryMode = "collect" },
                        )
                    }
                    ExpressiveToggleRow(
                        title = "First-login server notice",
                        subtitle = "Display a one-time notice popup when players log in.",
                        checked = serverNoticeEnabled,
                        onCheckedChange = { serverNoticeEnabled = it },
                    )
                    if (serverNoticeEnabled) {
                        OutlinedTextField(
                            value = serverNoticeVersion,
                            onValueChange = { serverNoticeVersion = it.filter(Char::isDigit) },
                            label = { Text("Notice version") },
                            supportingText = { Text("Increase this number to show the notice again to players who already read it.") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        OutlinedTextField(
                            value = serverNoticeTitle,
                            onValueChange = { serverNoticeTitle = it },
                            label = { Text("Popup title") },
                            singleLine = true,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        OutlinedTextField(
                            value = serverNoticeMsg,
                            onValueChange = { serverNoticeMsg = it },
                            label = { Text("Popup message") },
                            minLines = 2,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }

                    Button(
                        onClick = {
                            val req = JSONObject().apply {
                                put("method", "update_server_config")
                                put("cdn_server", cdnServer.trim().ifEmpty { "idolfestive" })
                                put("cdn_partial_file_capability", cdnPartial)
                                put("local_cdn_path", localCdnPath.trim())
                                put("cdn_fallback_enabled", cdnFallbackEnabled)
                                put("cdn_fallback_url", cdnFallbackUrl.trim().ifEmpty { DEFAULT_CDN })
                                put("timezone", timezoneInput.trim().ifEmpty { "UTC" })
                                put("maintenance_url", maintenanceUrl.trim())
                                put("tap_bond_gain", tapBondGain.toIntOrNull()?.coerceIn(1, 100000) ?: 20)
                                put("mission_multiplier", missionMultiplier.toIntOrNull()?.coerceIn(1, 100) ?: 1)
                                put("tutorial", tutorialEnabled)
                                put("subscription_mode", subscriptionMode)
                                put("subscription_gold_price", subGoldPrice.toIntOrNull()?.coerceIn(1, 1000000000) ?: 100)
                                put("subscription_coin_price", subCoinPrice.toIntOrNull()?.coerceIn(1, 1000000000) ?: 50)
                                put("telemetry_mode", telemetryMode)
                                put("crash_retention_days", crashRetentionDays.toIntOrNull()?.coerceIn(1, 365) ?: 30)
                                put("resource_config_type", resourceConfigType)
                                put("auto_judge_type", autoJudgeType)
                                put("server_notice_enabled", serverNoticeEnabled)
                                if (serverNoticeEnabled) put("server_notice_version", serverNoticeVersion.toInt())
                                put("server_notice_title", serverNoticeTitle.trim())
                                put("server_notice_message", serverNoticeMsg.trim())
                            }
                            execControl(req) {
                                infoMsg = "Saved CDN and gameplay configuration."
                            }
                        },
                        enabled = !busy && configLoaded && timezoneInput.isNotBlank() &&
                            (!serverNoticeEnabled || serverNoticeVersion.toIntOrNull() in 1..Int.MAX_VALUE) &&
                            tapBondGain.toIntOrNull() in 1..100000 && missionMultiplier.toIntOrNull() in 1..100 &&
                            subGoldPrice.toIntOrNull() in 1..1000000000 && subCoinPrice.toIntOrNull() in 1..1000000000 &&
                            crashRetentionDays.toIntOrNull() in 1..365,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Save Configuration", maxLines = 1)
                    }
                }
            }

            ManageSection.Backups -> {
                ExpressiveSectionCard {
                    ExpressiveCardHeader(title = "Workspace Snapshots (${backups.size})") {
                        OutlinedButton(onClick = { loadCurrentSection() }, enabled = !busy) {
                            Text("Refresh", maxLines = 1)
                        }
                    }
                    OutlinedTextField(
                        value = backupLabelInput,
                        onValueChange = { backupLabelInput = it },
                        label = { Text("Snapshot label (optional)") },
                        singleLine = true,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Button(
                        onClick = {
                            val req = JSONObject().put("method", "create_backup")
                            if (backupLabelInput.isNotBlank()) {
                                req.put("label", backupLabelInput.trim())
                            }
                            execControl(req) {
                                backupLabelInput = ""
                                infoMsg = "Created workspace backup snapshot."
                                loadCurrentSection()
                            }
                        },
                        enabled = !busy,
                    ) {
                        Text("Create Snapshot", maxLines = 1)
                    }
                    if (backups.isNotEmpty()) {
                        HorizontalDivider()
                        backups.forEach { b ->
                            val sid = b.optString("snapshot_id", b.optString("id", b.optString("name", "backup")))
                            val label = if (b.isNull("label")) "" else b.optString("label")
                            val ts = b.optString("created_at_utc", b.optString("created_at", ""))
                            val totalBytes = b.optLong("total_bytes", 0)
                            val files = b.optJSONArray("files")
                            val fileCount = files?.length() ?: 0
                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(
                                    text = sid,
                                    style = MaterialTheme.typography.titleSmall,
                                    fontFamily = FontFamily.Monospace,
                                )
                                Text(
                                    text = "${if (label.isBlank()) "No label" else label} | ${ts.ifBlank { "unknown date" }} | $fileCount files | $totalBytes bytes",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                ExpressiveActionWrap {
                                    OutlinedButton(
                                        onClick = {
                                            execControl(
                                                JSONObject()
                                                    .put("method", "verify_backup")
                                                    .put("snapshot_id", sid)
                                            ) { d ->
                                                backupVerifyData = d
                                                infoMsg = if (d?.optBoolean("valid", false) == true) {
                                                    "Verified snapshot $sid: ${d?.optInt("checked_files", 0) ?: 0} files OK."
                                                } else {
                                                    "Snapshot $sid failed verification."
                                                }
                                            }
                                        },
                                        enabled = !busy,
                                    ) {
                                        Text("Verify", maxLines = 1)
                                    }
                                    FilledTonalButton(
                                        onClick = {
                                            if (backupRestoreArmedId == sid) {
                                                execControl(
                                                    JSONObject()
                                                        .put("method", "restore_backup")
                                                        .put("snapshot_id", sid)
                                                ) { d ->
                                                    val restoredFiles = d?.optJSONArray("restored_files")?.length() ?: 0
                                                    val safety = d?.optString("safety_backup_id", "")
                                                    infoMsg = "Restored $restoredFiles files from $sid. Safety snapshot: $safety. Restart the server to reload settings and game data."
                                                    selectedAccountId = null
                                                    accountDetail = null
                                                    accounts = emptyList()
                                                    backupVerifyData = null
                                                    crashDetail = null
                                                    backupRestoreArmedId = null
                                                    loadCurrentSection()
                                                }
                                            } else {
                                                backupRestoreArmedId = sid
                                                backupDeleteArmedId = null
                                                infoMsg = "Tap Confirm Restore to restore snapshot $sid. A safety snapshot will be created first."
                                            }
                                        },
                                        enabled = !busy,
                                        colors = ButtonDefaults.filledTonalButtonColors(
                                            containerColor = MaterialTheme.colorScheme.errorContainer,
                                            contentColor = MaterialTheme.colorScheme.onErrorContainer,
                                        ),
                                    ) {
                                        Text(if (backupRestoreArmedId == sid) "Confirm Restore" else "Restore", maxLines = 1)
                                    }
                                    OutlinedButton(
                                        onClick = {
                                            if (backupDeleteArmedId == sid) {
                                                execControl(
                                                    JSONObject()
                                                        .put("method", "delete_backup")
                                                        .put("snapshot_id", sid)
                                                ) {
                                                    infoMsg = "Deleted snapshot $sid."
                                                    backupDeleteArmedId = null
                                                    loadCurrentSection()
                                                }
                                            } else {
                                                backupDeleteArmedId = sid
                                                backupRestoreArmedId = null
                                                infoMsg = "Tap Confirm Delete to permanently delete snapshot $sid."
                                            }
                                        },
                                        enabled = !busy,
                                        colors = ButtonDefaults.outlinedButtonColors(
                                            contentColor = MaterialTheme.colorScheme.error,
                                        ),
                                    ) {
                                        Text(if (backupDeleteArmedId == sid) "Confirm Delete" else "Delete", maxLines = 1)
                                    }
                                }
                            }
                            HorizontalDivider()
                        }
                    }
                    val verify = backupVerifyData
                    if (verify != null) {
                        HorizontalDivider()
                        Text(
                            text = "Verification ${verify.optString("snapshot_id", "")}",
                            style = MaterialTheme.typography.titleSmall,
                        )
                        ManageInfoRow("Valid", formatBool(verify.optBoolean("valid", false)))
                        ManageInfoRow("Checked files", verify.optInt("checked_files", 0).toString())
                        val errors = verify.optJSONArray("errors")
                        if (errors != null && errors.length() > 0) {
                            for (i in 0 until errors.length()) {
                                Text(
                                    text = "- ${errors.optString(i)}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.error,
                                )
                            }
                        }
                    }
                }

                ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    ExpressiveCardHeader(title = "Crash Reports (${crashReports.size})") {
                        OutlinedButton(
                            onClick = {
                                execControl(JSONObject().put("method", "purge_crash_reports"), "Permanently delete all crash reports?") { d ->
                                    infoMsg = "Purged ${d?.optInt("purged", 0)} crash reports."
                                    crashDetail = null
                                    loadCurrentSection()
                                }
                            },
                            enabled = !busy && crashReports.isNotEmpty(),
                        ) {
                            Text("Purge All", maxLines = 1)
                        }
                    }
                    if (crashReports.isEmpty()) {
                        Text(
                            text = "No local crash reports recorded.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        ManageRows(crashReports, "Search reports", 5) { _, r ->
                            val cid = r.optLong("id", 0)
                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(
                                    text = "#$cid | ${r.optString("source", "unity")} | ${formatUnixTs(r.optLong("received_at", 0))} | ${r.optInt("payload_size", 0)} bytes",
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                )
                                Text(
                                    text = r.optString("summary", ""),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                ExpressiveActionWrap {
                                    OutlinedButton(
                                        onClick = {
                                            execControl(
                                                JSONObject()
                                                    .put("method", "get_crash_report")
                                                    .put("id", cid)
                                            ) { d ->
                                                crashDetail = d
                                            }
                                        },
                                        enabled = !busy,
                                    ) {
                                        Text("Inspect", maxLines = 1)
                                    }
                                    OutlinedButton(
                                        onClick = {
                                            execControl(
                                                JSONObject()
                                                    .put("method", "delete_crash_report")
                                                    .put("id", cid),
                                                "Delete crash report #$cid and its saved file?",
                                            ) { d ->
                                                infoMsg = "Deleted crash report #$cid (payload removed: ${d?.optBoolean("file_removed", false) == true})."
                                                crashDetail = null
                                                loadCurrentSection()
                                            }
                                        },
                                        enabled = !busy,
                                        colors = ButtonDefaults.outlinedButtonColors(
                                            contentColor = MaterialTheme.colorScheme.error,
                                        ),
                                    ) {
                                        Text("Delete", maxLines = 1)
                                    }
                                }
                            }
                        }
                    }
                    val detail = crashDetail
                    if (detail != null) {
                        HorizontalDivider()
                        val report = detail.optJSONObject("report")
                        val inspection = detail.optJSONObject("inspection")
                        Text(
                            text = "Crash Report #${report?.optLong("id", 0) ?: 0} Details",
                            style = MaterialTheme.typography.titleSmall,
                        )
                        if (report != null) {
                            ManageInfoRow("Received", formatUnixTs(report.optLong("received_at", 0)))
                            ManageInfoRow("Source", report.optString("source", ""))
                            ManageInfoRow("Client IP", report.optString("client_ip", ""))
                            ManageInfoRow("App ID", report.optString("app_id", ""))
                            ManageInfoRow("Content type", report.optString("content_type", ""))
                            ManageInfoRow("Payload size", "${report.optLong("payload_size", 0)} bytes")
                            ManageInfoRow("File path", report.optString("file_path", ""))
                            ManageInfoRow("Summary", report.optString("summary", ""))
                            if (report.optString("body_preview", "").isNotBlank()) {
                                Text("Body preview", style = MaterialTheme.typography.labelLarge)
                                Text(
                                    text = report.optString("body_preview", ""),
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                )
                            }
                        }
                        if (inspection != null) {
                            ManageInfoRow("Payload file exists", formatBool(inspection.optBoolean("file_exists", false)))
                            ManageInfoRow("Payload file size", "${inspection.optLong("file_size", 0)} bytes")
                            ManageInfoRow("Preview bytes", "${inspection.optInt("preview_bytes_read", 0)}${if (inspection.optBoolean("truncated", false)) " (truncated)" else ""}")
                            ManageInfoRow("Mostly text", formatBool(inspection.optBoolean("is_mostly_text", false)))
                            if (inspection.optString("text_preview", "").isNotBlank()) {
                                Surface(
                                    shape = MaterialTheme.shapes.small,
                                    color = MaterialTheme.colorScheme.surfaceContainerLowest,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Text(
                                        text = inspection.optString("text_preview", ""),
                                        style = MaterialTheme.typography.bodySmall,
                                        fontFamily = FontFamily.Monospace,
                                        modifier = Modifier.padding(10.dp),
                                    )
                                }
                            }
                            if (inspection.optString("hex_preview", "").isNotBlank()) {
                                Surface(
                                    shape = MaterialTheme.shapes.small,
                                    color = MaterialTheme.colorScheme.surfaceContainerLowest,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Text(
                                        text = inspection.optString("hex_preview", ""),
                                        style = MaterialTheme.typography.bodySmall,
                                        fontFamily = FontFamily.Monospace,
                                        modifier = Modifier.padding(10.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }

            ManageSection.Logs -> {
                ExpressiveSectionCard {
                    Text("Server Log Tail (${logLines.size} lines)", style = MaterialTheme.typography.titleMedium)
                    Surface(
                        shape = MaterialTheme.shapes.small,
                        color = MaterialTheme.colorScheme.surfaceContainerLowest,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = if (logLines.isEmpty()) "No server log lines yet." else logLines.joinToString("\n"),
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                            modifier = Modifier.padding(12.dp),
                        )
                    }
                }

                ExpressiveSectionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    ExpressiveCardHeader(title = "HTTP Traffic (${httpTraffic.size})") {
                        OutlinedButton(
                            onClick = {
                                execControl(JSONObject().put("method", "clear_http_traffic"), "Clear the HTTP traffic history?") {
                                    httpTraffic = emptyList()
                                    infoMsg = "Cleared HTTP traffic buffer."
                                }
                            },
                            enabled = !busy && httpTraffic.isNotEmpty(),
                        ) {
                            Text("Clear", maxLines = 1)
                        }
                    }
                    if (httpTraffic.isEmpty()) {
                        Text(
                            text = "No recent HTTP traffic captured.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        ManageRows(httpTraffic, "Path, status or client address") { _, row ->
                            Text(
                                text = "${row.optInt("status")} ${row.optString("method")} ${row.optString("path")}\n${row.optString("timestamp_utc")} • ${row.optString("latency_ms")} ms\n${row.optString("effective_client_ip")}",
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace,
                            )
                        }
                    }
                }
            }
        }
    }
}
