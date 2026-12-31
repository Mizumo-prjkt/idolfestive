package io.idolfestive.server

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Build
import androidx.compose.material.icons.rounded.Dashboard
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.idolfestive.server.data.AppMode
import io.idolfestive.server.data.AppPreferences
import io.idolfestive.server.ui.components.ExpressiveStatusPill
import io.idolfestive.server.ui.screens.ApkPatcherScreen
import io.idolfestive.server.ui.screens.HomeScreen
import io.idolfestive.server.ui.screens.ManageScreen
import io.idolfestive.server.ui.screens.SettingsScreen
import io.idolfestive.server.ui.setup.SetupWizardScreen
import io.idolfestive.server.ui.theme.IdolFestiveTheme
import io.idolfestive.server.ui.theme.LocalIdolFestiveMetrics

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val prefs = AppPreferences(this)
        setContent {
            IdolFestiveServerAppRoot(prefs = prefs)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun IdolFestiveServerAppRoot(prefs: AppPreferences) {
    var settings by remember { mutableStateOf(prefs.load()) }
    var showSetup by remember { mutableStateOf(!settings.setupCompleted) }
    var selectedTab by remember { mutableIntStateOf(0) }

    IdolFestiveTheme(
        themeMode = settings.themeMode,
        dynamicColor = settings.dynamicColor,
    ) {
        if (showSetup || !settings.setupCompleted) {
            SetupWizardScreen(
                initialSettings = settings,
                firstTimeMode = !settings.setupCompleted,
                onPreviewTheme = { mode, dynamic ->
                    settings = settings.copy(themeMode = mode, dynamicColor = dynamic)
                },
                onComplete = { completed ->
                    prefs.save(completed)
                    settings = completed
                    showSetup = false
                },
                onExit = {
                    if (settings.setupCompleted) {
                        showSetup = false
                    }
                },
            )
        } else {
            val metrics = LocalIdolFestiveMetrics.current
            val titles = listOf("IdolFestive", "Manage", "APK Patcher", "Settings")
            val navLabels = listOf("Home", "Manage", "Patcher", "Settings")
            val navIcons = listOf(
                Icons.Rounded.Home,
                Icons.Rounded.Dashboard,
                Icons.Rounded.Build,
                Icons.Rounded.Settings,
            )
            val isClient = settings.appMode == AppMode.Client

            Scaffold(
                modifier = Modifier
                    .fillMaxSize()
                    .imePadding(),
                containerColor = MaterialTheme.colorScheme.surface,
                topBar = {
                    TopAppBar(
                        title = {
                            Text(
                                text = titles[selectedTab],
                                style = if (metrics.isCompactWidth) {
                                    MaterialTheme.typography.titleLarge
                                } else {
                                    MaterialTheme.typography.headlineSmall
                                },
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                        actions = {
                            ExpressiveStatusPill(
                                text = if (isClient) "Client Mode" else "Standalone",
                                containerColor = if (isClient) {
                                    MaterialTheme.colorScheme.tertiaryContainer
                                } else {
                                    MaterialTheme.colorScheme.secondaryContainer
                                },
                                contentColor = if (isClient) {
                                    MaterialTheme.colorScheme.onTertiaryContainer
                                } else {
                                    MaterialTheme.colorScheme.onSecondaryContainer
                                },
                                modifier = Modifier.padding(end = 12.dp),
                            )
                        },
                        colors = TopAppBarDefaults.topAppBarColors(
                            containerColor = MaterialTheme.colorScheme.surface,
                            scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer,
                        ),
                    )
                },
                bottomBar = {
                    if (!metrics.isLandscapeRail) {
                        val navItemColors = NavigationBarItemDefaults.colors(
                            selectedIconColor = MaterialTheme.colorScheme.onSecondaryContainer,
                            selectedTextColor = MaterialTheme.colorScheme.secondary,
                            indicatorColor = MaterialTheme.colorScheme.secondaryContainer,
                            unselectedIconColor = MaterialTheme.colorScheme.onSurfaceVariant,
                            unselectedTextColor = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        NavigationBar(
                            containerColor = MaterialTheme.colorScheme.surfaceContainer,
                            tonalElevation = 0.dp,
                        ) {
                            navLabels.forEachIndexed { idx, label ->
                                NavigationBarItem(
                                    selected = selectedTab == idx,
                                    onClick = { selectedTab = idx },
                                    icon = { Icon(navIcons[idx], contentDescription = label) },
                                    label = { Text(label, maxLines = 1) },
                                    colors = navItemColors,
                                )
                            }
                        }
                    }
                },
            ) { innerPadding ->
                Row(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(innerPadding),
                ) {
                    if (metrics.isLandscapeRail) {
                        val railColors = NavigationRailItemDefaults.colors(
                            selectedIconColor = MaterialTheme.colorScheme.onSecondaryContainer,
                            selectedTextColor = MaterialTheme.colorScheme.secondary,
                            indicatorColor = MaterialTheme.colorScheme.secondaryContainer,
                            unselectedIconColor = MaterialTheme.colorScheme.onSurfaceVariant,
                            unselectedTextColor = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        NavigationRail(
                            containerColor = MaterialTheme.colorScheme.surfaceContainer,
                        ) {
                            navLabels.forEachIndexed { idx, label ->
                                NavigationRailItem(
                                    selected = selectedTab == idx,
                                    onClick = { selectedTab = idx },
                                    icon = { Icon(navIcons[idx], contentDescription = label) },
                                    label = { Text(label, maxLines = 1) },
                                    colors = railColors,
                                )
                            }
                        }
                    }

                    Box(modifier = Modifier.weight(1f).fillMaxSize()) {
                        when (selectedTab) {
                            0 -> HomeScreen(
                                settings = settings,
                                onUpdateSettings = { updated ->
                                    prefs.save(updated)
                                    settings = updated
                                },
                                onNavigateToTab = { tab -> selectedTab = tab },
                            )
                            1 -> ManageScreen(
                                settings = settings,
                                onNavigateToHome = { selectedTab = 0 },
                            )
                            2 -> ApkPatcherScreen(
                                settings = settings,
                            )
                            else -> SettingsScreen(
                                settings = settings,
                                onUpdateSettings = { updated ->
                                    prefs.save(updated)
                                    settings = updated
                                },
                                onOpenSetupWizard = { showSetup = true },
                            )
                        }
                    }
                }
            }
        }
    }
}
