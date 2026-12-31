use crate::pill::Pill;
use crate::accounts::{AccountsEvent, AccountsPanel};
use crate::adb::{AdbPanel, AdbPanelEvent};
use crate::apk::ApkPatcherPanel;
use crate::app_state::{GuiLaunchOptions, LoadStatus, RuntimeSnapshot, load_runtime_snapshot};
use crate::backups::{BackupsEvent, BackupsPanel};
use crate::catalog::CatalogPanel;
use crate::connect::{ConnectEvent, ConnectPanel};
use crate::events::EventsPanel;
use crate::help_resources::{HelpResourcesEvent, HelpResourcesPanel, HelpResourcesTab};
use crate::logs::{LogSource, RuntimeLogHub, RuntimeLogsPanel};
use crate::notices::NoticesPanel;
use crate::overview::{OverviewEvent, OverviewPanel};
use crate::settings::{SettingsEvent, SettingsPanel};
use crate::setup::{SetupEvent, SetupWizardPanel};
use crate::sources::{DataSourcesEvent, DataSourcesPanel};
use crate::sysmon::SysmonPanel;
use crate::traffic::HttpTrafficPanel;
use idolfestive_core::{DataSourceMode, RegionInitMode, RuntimeConfig};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Side, Sizable as _, StyledExt as _, Theme, ThemeMode, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    sidebar::{
        Sidebar, SidebarCollapsible, SidebarGroup, SidebarMenu, SidebarMenuItem,
        SidebarToggleButton,
    },
    status_bar::StatusBar,

    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Image, ImageFormat,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Render, SharedString,
    Styled as _, StyledImage as _, Subscription, Task, Window, actions, div, img,
    prelude::FluentBuilder as _, px,
};
use std::sync::{Arc, OnceLock};

const SIDEBAR_APP_ICON_PNG: &[u8] = include_bytes!("../../../packaging/icons/idolfestive-64.png");

fn sidebar_app_icon() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    ICON.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, SIDEBAR_APP_ICON_PNG.to_vec())))
        .clone()
}

actions!(
    idolfestive_gui,
    [
        NavConnect,
        NavOverview,
        NavSources,
        NavTraffic,
        NavAdb,
        NavLogs,
        NavCatalog,
        NavAccounts,
        NavNotices,
        NavEvents,
        NavBackups,
        NavApkPatcher,
        NavSysmon,
        NavSettings,
        NavSetup,
        NavHelpResources,
        ReloadData,
        ToggleSidebar,
        ToggleTheme,
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavSection {
    Connect,
    Overview,
    DataSources,
    HttpTraffic,
    Adb,
    RuntimeLogs,
    Catalog,
    Accounts,
    Notices,
    Events,
    Backups,
    ApkPatcher,
    Sysmon,
    Settings,
    Setup,
    HelpResources,
}

impl NavSection {
    fn label(self) -> &'static str {
        match self {
            Self::Connect => "Connect Phone",
            Self::Overview => "Overview",
            Self::DataSources => "Data Sources",
            Self::HttpTraffic => "HTTP Traffic",
            Self::Adb => "ADB & Devices",
            Self::RuntimeLogs => "Runtime Logs",
            Self::Catalog => "Game Catalog",
            Self::Accounts => "Accounts",
            Self::Notices => "Notices",
            Self::Events => "Live Events",
            Self::Backups => "Backups",
            Self::ApkPatcher => "APK Patcher",
            Self::Sysmon => "Process & IRQ",
            Self::Settings => "Settings",
            Self::Setup => "Setup Wizard",
            Self::HelpResources => "Help & Resources",
        }
    }
}

pub struct ControlPanelShell {
    options: GuiLaunchOptions,
    log_hub: Arc<RuntimeLogHub>,
    setup_completed: bool,
    active_section: NavSection,
    sidebar_collapsed: bool,
    active_mode: DataSourceMode,
    active_region_mode: RegionInitMode,
    include_asset_index: bool,
    status: LoadStatus,
    load_revision: u64,
    load_task: Option<Task<()>>,
    focus_handle: FocusHandle,
    connect: Entity<ConnectPanel>,
    overview: Entity<OverviewPanel>,
    sources: Entity<DataSourcesPanel>,
    traffic: Entity<HttpTrafficPanel>,
    adb: Entity<AdbPanel>,
    logs_panel: Entity<RuntimeLogsPanel>,
    catalog: Entity<CatalogPanel>,
    accounts: Entity<AccountsPanel>,
    notices: Entity<NoticesPanel>,
    events: Entity<EventsPanel>,
    backups: Entity<BackupsPanel>,
    apk_patcher: Entity<ApkPatcherPanel>,
    sysmon: Entity<SysmonPanel>,
    settings: Entity<SettingsPanel>,
    setup: Entity<SetupWizardPanel>,
    help_resources: Entity<HelpResourcesPanel>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for ControlPanelShell {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ControlPanelShell {
    pub fn new(options: GuiLaunchOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ws_root = options.workspace_root().to_path_buf();
        let persisted_cfg = RuntimeConfig::load_existing(&ws_root.join("config.json")).ok();
        if let Some(theme_pref) = persisted_cfg
            .as_ref()
            .and_then(RuntimeConfig::normalized_gui_theme)
        {
            let mode = if theme_pref == "dark" {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
            Theme::change(mode, Some(window), cx);
        }

        let initial_mode = if options.initial_mode() == DataSourceMode::RealStatic {
            match persisted_cfg.as_ref().and_then(|c| c.preferred_data_mode) {
                Some(DataSourceMode::SymlinkRef) => DataSourceMode::SymlinkRef,
                _ => DataSourceMode::RealStatic,
            }
        } else {
            options.initial_mode()
        };
        let initial_region = options.initial_region_mode();
        let setup_completed = persisted_cfg
            .as_ref()
            .map(|c| c.setup_completed)
            .unwrap_or(false);
        let log_hub = Arc::new(RuntimeLogHub::new());

        let paired_phone_ready = setup_completed
            && idolfestive_core::AuthorizedClientsStore::load(
                &idolfestive_core::authorized_clients_path(&ws_root),
            )
            .map(|store| store.active_count() > 0)
            .unwrap_or(false);
        let start_section = if !setup_completed {
            NavSection::Setup
        } else if paired_phone_ready {
            NavSection::Overview
        } else {
            NavSection::Connect
        };
        log_hub.info(
            LogSource::Gui,
            format!(
                "Control panel initialized (workspace={}, data_mode={}, region_mode={})",
                ws_root.display(),
                initial_mode,
                initial_region
            ),
        );

        let connect = cx.new(|cx| {
            ConnectPanel::new(
                options.workspace_root().to_path_buf(),
                log_hub.clone(),
                window,
                cx,
            )
        });
        let overview = cx.new(|cx| OverviewPanel::new(options.clone(), log_hub.clone(), cx));
        let sources = cx.new(|_| DataSourcesPanel::new(initial_mode, initial_region));
        let traffic = cx.new(|cx| HttpTrafficPanel::new(ws_root.clone(), window, cx));
        let adb = cx.new(|cx| AdbPanel::new(log_hub.clone(), window, cx));
        let logs_panel =
            cx.new(|cx| RuntimeLogsPanel::new(ws_root.clone(), log_hub.clone(), window, cx));
        let catalog = cx.new(|cx| CatalogPanel::new(window, cx));
        let accounts = cx.new(|cx| AccountsPanel::new(window, cx));
        let notices = cx.new(|cx| NoticesPanel::new(window, cx));
        let events = cx.new(|cx| EventsPanel::new(window, cx));
        let backups = cx.new(|cx| BackupsPanel::new(window, cx));
        let apk_patcher = cx.new(|cx| ApkPatcherPanel::new(ws_root.clone(), window, cx));
        let sysmon = cx.new(|cx| SysmonPanel::new(window, cx));
        let settings = cx.new(|cx| SettingsPanel::new(ws_root.clone(), window, cx));
        let setup = cx.new(|cx| {
            SetupWizardPanel::new(
                ws_root,
                initial_mode,
                initial_region,
                !setup_completed,
                window,
                cx,
            )
        });
        let help_resources = cx.new(|cx| HelpResourcesPanel::new(window, cx));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &connect,
            window,
            |this, _, event: &ConnectEvent, window, cx| match event {
                ConnectEvent::ConfigSaved {
                    config,
                    restart_server,
                    start_server,
                } => {
                    this.overview.update(cx, |panel, cx| {
                        panel.apply_config_change(config);
                        if *restart_server {
                            panel.restart_server(window, cx);
                        } else if *start_server {
                            panel.start_server(window, cx);
                        }
                    });
                    this.trigger_load(
                        this.active_mode,
                        config.region_init_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
                ConnectEvent::OpenSettings => {
                    this.open_settings_data_paths(window, cx);
                }
                ConnectEvent::OpenApkPatcher => {
                    this.navigate(NavSection::ApkPatcher, window, cx);
                }
                ConnectEvent::OpenAdb => {
                    this.navigate(NavSection::Adb, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &overview,
            window,
            |this, _, event: &OverviewEvent, window, cx| match event {
                OverviewEvent::ReloadRequested { include_assets } => {
                    this.trigger_load(
                        this.active_mode,
                        this.active_region_mode,
                        *include_assets,
                        window,
                        cx,
                    );
                }
                OverviewEvent::OpenLogsRequested(tab) => {
                    this.logs_panel.update(cx, |panel, cx| panel.open_tab(*tab, cx));
                    this.navigate(NavSection::RuntimeLogs, window, cx);
                }
                OverviewEvent::OpenSettingsPaths => {
                    this.open_settings_data_paths(window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &sources,
            window,
            |this, _, event: &DataSourcesEvent, window, cx| match event {
                DataSourcesEvent::ModeSelected(mode) => {
                    this.log_hub
                        .info(LogSource::Gui, format!("Switched data source mode to {}", mode));
                    this.trigger_load(
                        *mode,
                        this.active_region_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
                DataSourcesEvent::RegionModeSelected(region_mode) => {
                    this.log_hub.info(
                        LogSource::Gui,
                        format!("Switched regional backend layer to {}", region_mode),
                    );
                    this.trigger_load(
                        this.active_mode,
                        *region_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
                DataSourcesEvent::ReprobeRequested => {
                    this.log_hub
                        .info(LogSource::System, "Re-probing workspace data sources");
                    this.trigger_load(
                        this.active_mode,
                        this.active_region_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
                DataSourcesEvent::OpenSettingsPaths => {
                    this.open_settings_data_paths(window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &accounts,
            window,
            |this, _, event: &AccountsEvent, window, cx| match event {
                AccountsEvent::AccountsChanged => {
                    this.trigger_load(
                        this.active_mode,
                        this.active_region_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
                AccountsEvent::OpenHelpResourcesItems => {
                    this.help_resources
                        .update(cx, |panel, cx| panel.open_tab(HelpResourcesTab::ItemCatalog, cx));
                    this.navigate(NavSection::HelpResources, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &help_resources,
            window,
            |this, _, event: &HelpResourcesEvent, window, cx| match event {
                HelpResourcesEvent::PrefillPresent {
                    content_type,
                    content_id,
                    amount,
                    label,
                } => {
                    this.accounts.update(cx, |panel, cx| {
                        panel.prefill_present(*content_type, *content_id, *amount, label, window, cx);
                    });
                    this.navigate(NavSection::Accounts, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &backups,
            window,
            |this, _, event: &BackupsEvent, window, cx| match event {
                BackupsEvent::Restored => {
                    this.log_hub
                        .info(LogSource::System, "Backup snapshot restored; reloading workspace");
                    this.trigger_load(
                        this.active_mode,
                        this.active_region_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &adb,
            window,
            |this, _, event: &AdbPanelEvent, window, cx| match event {
                AdbPanelEvent::ConfigSaved(cfg) => {
                    this.log_hub.info(
                        LogSource::Adb,
                        format!(
                            "ADB config saved (auto_reverse={}, pinned='{}', excluded={})",
                            cfg.adb.auto_reverse_on_start,
                            cfg.adb.preferred_serial,
                            cfg.adb.excluded_serials.len()
                        ),
                    );
                    this.trigger_load(
                        this.active_mode,
                        cfg.region_init_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &settings,
            window,
            |this, _, event: &SettingsEvent, window, cx| match event {
                SettingsEvent::ConfigSaved(cfg) => {
                    this.log_hub.info(
                        LogSource::Gui,
                        format!(
                            "Saved config.json (addr={}, cdn={}, region_mode={})",
                            cfg.server_address, cfg.cdn_server, cfg.region_init_mode
                        ),
                    );
                    this.trigger_load(
                        this.active_mode,
                        cfg.region_init_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
                SettingsEvent::OpenSetupWizard => {
                    this.navigate(NavSection::Setup, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &setup,
            window,
            |this, _, event: &SetupEvent, window, cx| match event {
                SetupEvent::Completed {
                    config,
                    preferred_mode,
                } => {
                    this.setup_completed = true;
                    this.setup
                        .update(cx, |panel, cx| panel.set_first_time_mode(false, cx));
                    this.log_hub.info(
                        LogSource::Gui,
                        format!(
                            "Completed Setup Wizard (mode={}, region={}, addr={}, telemetry={}, theme={})",
                            preferred_mode,
                            config.region_init_mode,
                            config.server_address,
                            config.telemetry_mode,
                            config.gui_theme
                        ),
                    );
                    this.navigate(NavSection::Connect, window, cx);
                    this.trigger_load(
                        *preferred_mode,
                        config.region_init_mode,
                        this.include_asset_index,
                        window,
                        cx,
                    );
                }
                SetupEvent::Skipped => {
                    if this.setup_completed {
                        this.navigate(NavSection::Overview, window, cx);
                    }
                }
            },
        ));

        let mut shell = Self {
            options,
            log_hub,
            setup_completed,
            active_section: start_section,
            sidebar_collapsed: false,
            active_mode: initial_mode,
            active_region_mode: initial_region,
            include_asset_index: false,
            status: LoadStatus::Loading { mode: initial_mode },
            load_revision: 0,
            load_task: None,
            focus_handle: cx.focus_handle(),
            connect,
            overview,
            sources,
            traffic,
            adb,
            logs_panel,
            catalog,
            accounts,
            notices,
            events,
            backups,
            apk_patcher,
            sysmon,
            settings,
            setup,
            help_resources,
            _subscriptions: subscriptions,
        };
        shell.trigger_load(initial_mode, initial_region, false, window, cx);
        shell
    }

    fn trigger_load(
        &mut self,
        mode: DataSourceMode,
        region_mode: RegionInitMode,
        include_assets: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_mode = mode;
        self.active_region_mode = region_mode;
        self.include_asset_index = include_assets;
        self.load_revision = self.load_revision.wrapping_add(1);
        let revision = self.load_revision;
        self.status = LoadStatus::Loading { mode };
        self.broadcast_status(window, cx);

        let options = self.options.clone();
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    load_runtime_snapshot(&options, mode, region_mode, include_assets)
                })
                .await;

            let _ = this.update_in(cx, |this, window, cx| {
                // Ignore stale background probes when the user switched modes mid-flight.
                if this.load_revision != revision {
                    return;
                }
                match result {
                    Ok(snapshot) => {
                        let snap = Arc::new(snapshot);
                        this.log_hub.info(
                            LogSource::System,
                            format!(
                                "Loaded workspace snapshot in {:.0} ms (mode={}, region={}, locales={}, cards={}, users={})",
                                snap.total_load_ms,
                                snap.paths.effective_mode,
                                snap.region_init_mode,
                                snap.locales.locales.len(),
                                snap.catalog.cards.len(),
                                snap.users.len()
                            ),
                        );
                        if snap.config.setup_completed && !this.setup_completed {
                            this.setup_completed = true;
                            this.setup
                                .update(cx, |panel, cx| panel.set_first_time_mode(false, cx));
                        }
                        this.status = LoadStatus::Loaded(snap.clone());
                        this.broadcast_status(window, cx);
                        if include_assets {
                            window.push_notification(
                                Notification::success(format!(
                                    "Indexed {} metapacks / {} packs ({})",
                                    snap.catalog.asset_metapacks,
                                    snap.catalog.asset_packs,
                                    snap.region_init_mode
                                ))
                                .title("Asset index ready"),
                                cx,
                            );
                        }
                    }
                    Err(err) => {
                        this.log_hub.error(
                            LogSource::System,
                            format!("Workspace snapshot load failed ({} mode): {}", mode, err),
                        );
                        this.status = LoadStatus::Failed {
                            mode,
                            message: err.to_string(),
                        };
                        this.broadcast_status(window, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn broadcast_status(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.connect
            .update(cx, |panel, cx| panel.set_status(&self.status, cx));
        self.overview
            .update(cx, |panel, cx| panel.set_status(&self.status, cx));
        self.sources.update(cx, |panel, cx| {
            panel.set_status(&self.status, self.active_region_mode, cx)
        });
        self.traffic
            .update(cx, |panel, cx| panel.set_status(&self.status, window, cx));
        self.adb
            .update(cx, |panel, cx| panel.set_status(&self.status, window, cx));
        self.logs_panel
            .update(cx, |panel, cx| panel.set_status(&self.status, cx));
        self.catalog
            .update(cx, |panel, cx| panel.set_status(&self.status, cx));
        self.accounts
            .update(cx, |panel, cx| panel.set_status(&self.status, window, cx));
        self.notices
            .update(cx, |panel, cx| panel.set_status(&self.status, window, cx));
        self.events
            .update(cx, |panel, cx| panel.set_status(&self.status, window, cx));
        self.backups
            .update(cx, |panel, cx| panel.set_status(&self.status, cx));
        self.apk_patcher
            .update(cx, |panel, cx| panel.set_status(&self.status, window, cx));
        self.settings
            .update(cx, |panel, cx| panel.set_status(&self.status, window, cx));
        self.setup
            .update(cx, |panel, cx| panel.set_status(&self.status, window, cx));
        self.help_resources
            .update(cx, |panel, cx| panel.set_status(&self.status, cx));
    }

    fn open_settings_data_paths(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |panel, cx| panel.open_data_paths_tab(cx));
        self.navigate(NavSection::Settings, window, cx);
    }

    fn navigate(&mut self, section: NavSection, window: &mut Window, cx: &mut Context<Self>) {
        if !self.setup_completed && section != NavSection::Setup {
            self.active_section = NavSection::Setup;
            cx.notify();
            return;
        }
        self.active_section = section;
        match section {
            NavSection::HttpTraffic => {
                self.traffic
                    .update(cx, |panel, cx| panel.refresh(window, cx));
            }
            NavSection::Adb => {
                self.adb.update(cx, |panel, cx| panel.refresh(window, cx));
            }
            NavSection::Sysmon => {
                self.sysmon
                    .update(cx, |panel, cx| panel.refresh(window, cx));
            }
            NavSection::Notices => {
                self.notices
                    .update(cx, |panel, cx| panel.refresh(window, cx));
            }
            NavSection::Events => {
                self.events
                    .update(cx, |panel, cx| panel.refresh(window, cx));
            }
            NavSection::Setup => {
                self.setup
                    .update(cx, |panel, cx| panel.reset_to_start(cx));
            }
            _ => {}
        }
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.active_section;
        let collapsed = self.sidebar_collapsed;
        let is_dark = theme.mode.is_dark();

        Sidebar::new("idolfestive-sidebar")
            .side(Side::Left)
            .collapsible(SidebarCollapsible::Icon)
            .collapsed(collapsed)
            .header(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .when(!collapsed, |el| {
                        el.child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    img(sidebar_app_icon())
                                        .w(px(28.))
                                        .h(px(28.))
                                        .rounded_md()
                                        .object_fit(ObjectFit::Cover),
                                )
                                .child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(theme.sidebar_foreground)
                                                .child("IdolFestive"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child("Rust Control Panel"),
                                        ),
                                ),
                        )
                    })
                    .child(
                        SidebarToggleButton::new()
                            .side(Side::Left)
                            .collapsed(collapsed)
                            .accessibility_label("Toggle navigation sidebar")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_collapsed = !this.sidebar_collapsed;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                SidebarGroup::new("Runtime").child(
                    SidebarMenu::new()
                        .child(
                            SidebarMenuItem::new(NavSection::Connect.label())
                                .icon(IconName::Wifi)
                                .active(active == NavSection::Connect)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Connect, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::Overview.label())
                                .icon(IconName::LayoutDashboard)
                                .active(active == NavSection::Overview)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Overview, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::DataSources.label())
                                .icon(IconName::Folder)
                                .active(active == NavSection::DataSources)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::DataSources, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::HttpTraffic.label())
                                .icon(IconName::Globe)
                                .active(active == NavSection::HttpTraffic)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::HttpTraffic, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::Adb.label())
                                .icon(IconName::Smartphone)
                                .active(active == NavSection::Adb)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Adb, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::RuntimeLogs.label())
                                .icon(IconName::Activity)
                                .active(active == NavSection::RuntimeLogs)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::RuntimeLogs, window, cx);
                                })),
                        ),
                ),
            )
            .child(
                SidebarGroup::new("Game & Accounts").child(
                    SidebarMenu::new()
                        .child(
                            SidebarMenuItem::new(NavSection::Catalog.label())
                                .icon(IconName::Database)
                                .active(active == NavSection::Catalog)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Catalog, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::Accounts.label())
                                .icon(IconName::Users)
                                .active(active == NavSection::Accounts)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Accounts, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::Notices.label())
                                .icon(IconName::Bell)
                                .active(active == NavSection::Notices)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Notices, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::Events.label())
                                .icon(IconName::Gift)
                                .active(active == NavSection::Events)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Events, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::Backups.label())
                                .icon(IconName::Archive)
                                .active(active == NavSection::Backups)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Backups, window, cx);
                                })),
                        ),
                ),
            )
            .child(
                SidebarGroup::new("System").child(
                    SidebarMenu::new()
                        .child(
                            SidebarMenuItem::new(NavSection::ApkPatcher.label())
                                .icon(IconName::Zap)
                                .active(active == NavSection::ApkPatcher)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::ApkPatcher, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::Sysmon.label())
                                .icon(IconName::Cpu)
                                .active(active == NavSection::Sysmon)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Sysmon, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::Settings.label())
                                .icon(IconName::Settings)
                                .active(active == NavSection::Settings)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::Settings, window, cx);
                                })),
                        )
                        .child(
                            SidebarMenuItem::new(NavSection::HelpResources.label())
                                .icon(IconName::BookOpen)
                                .active(active == NavSection::HelpResources)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate(NavSection::HelpResources, window, cx);
                                })),
                        ),
                ),
            )
            .footer(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("sidebar-reload-btn")
                            .ghost()
                            .small()
                            .icon(IconName::RefreshCw)
                            .accessibility_label("Reload workspace snapshot")
                            .when(!collapsed, |b| b.label("Reload"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.trigger_load(
                                    this.active_mode,
                                    this.active_region_mode,
                                    this.include_asset_index,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("sidebar-theme-btn")
                            .ghost()
                            .small()
                            .icon(if is_dark {
                                IconName::Sun
                            } else {
                                IconName::Moon
                            })
                            .accessibility_label("Toggle light and dark theme")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_theme(window, cx);
                            })),
                    ),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let region_tag = Pill::secondary()
            .small()
            .child(SharedString::from(format!("layer: {}", self.active_region_mode)));

        let (mode_tag, detail_text, mem_text) = match &self.status {
            LoadStatus::Loading { mode } => (
                Pill::secondary()
                    .small()
                    .child(SharedString::from(format!(
                        "loading ({})",
                        if mode.is_legacy() {
                            "auto [LEGACY]".to_string()
                        } else {
                            mode.to_string()
                        }
                    ))),
                "Inspecting workspace and SQLite data...".to_string(),
                String::new(),
            ),
            LoadStatus::Loaded(snap) => {
                let snap: &RuntimeSnapshot = snap.as_ref();
                let mem = snap
                    .memory
                    .as_ref()
                    .map(|m| format!("RSS {:.1} MiB", m.rss_mib()))
                    .unwrap_or_default();
                (
                    Pill::success()
                        .small()
                        .child(SharedString::from(snap.paths.effective_mode.to_string())),
                    format!(
                        "{} locales | {} cards | {} accounts | loaded in {:.0} ms",
                        snap.locales.locales.len(),
                        snap.catalog.cards.len(),
                        snap.users.len(),
                        snap.total_load_ms
                    ),
                    mem,
                )
            }
            LoadStatus::Failed { mode, .. } => (
                Pill::danger()
                    .small()
                    .child(SharedString::from(format!("{} failed", mode))),
                "Missing server directories: open Settings -> Data Paths to point to your files"
                    .to_string(),
                String::new(),
            ),
        };

        StatusBar::new()
            .left(mode_tag)
            .left(region_tag)
            .left(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(detail_text),
            )
            .right(
                div()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(mem_text),
            )
            .right(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.active_section.label()),
            )
    }
    fn toggle_theme(&self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if cx.theme().mode.is_dark() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        Theme::change(next, Some(window), cx);
        let cfg_path = self.options.workspace_root().join("config.json");
        if let Ok(mut cfg) = RuntimeConfig::load_existing(&cfg_path) {
            cfg.gui_theme = if next.is_dark() {
                "dark".to_string()
            } else {
                "light".to_string()
            };
            let _ = cfg.save(&cfg_path);
        }
    }
}

impl Render for ControlPanelShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        let fg = cx.theme().foreground;

        let first_time_lock = !self.setup_completed;
        let active_panel = if first_time_lock {
            self.setup.clone().into_any_element()
        } else {
            match self.active_section {
                NavSection::Connect => self.connect.clone().into_any_element(),
                NavSection::Overview => self.overview.clone().into_any_element(),
                NavSection::DataSources => self.sources.clone().into_any_element(),
                NavSection::HttpTraffic => self.traffic.clone().into_any_element(),
                NavSection::Adb => self.adb.clone().into_any_element(),
                NavSection::RuntimeLogs => self.logs_panel.clone().into_any_element(),
                NavSection::Catalog => self.catalog.clone().into_any_element(),
                NavSection::Accounts => self.accounts.clone().into_any_element(),
                NavSection::Notices => self.notices.clone().into_any_element(),
                NavSection::Events => self.events.clone().into_any_element(),
                NavSection::Backups => self.backups.clone().into_any_element(),
                NavSection::ApkPatcher => self.apk_patcher.clone().into_any_element(),
                NavSection::Sysmon => self.sysmon.clone().into_any_element(),
                NavSection::Settings => self.settings.clone().into_any_element(),
                NavSection::Setup => self.setup.clone().into_any_element(),
                NavSection::HelpResources => self.help_resources.clone().into_any_element(),
            }
        };

        v_flex()
            .key_context("ControlPanelShell")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &NavConnect, window, cx| {
                this.navigate(NavSection::Connect, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavOverview, window, cx| {
                this.navigate(NavSection::Overview, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSources, window, cx| {
                this.navigate(NavSection::DataSources, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavTraffic, window, cx| {
                this.navigate(NavSection::HttpTraffic, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavAdb, window, cx| {
                this.navigate(NavSection::Adb, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavLogs, window, cx| {
                this.navigate(NavSection::RuntimeLogs, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavCatalog, window, cx| {
                this.navigate(NavSection::Catalog, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavAccounts, window, cx| {
                this.navigate(NavSection::Accounts, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavNotices, window, cx| {
                this.navigate(NavSection::Notices, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavEvents, window, cx| {
                this.navigate(NavSection::Events, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavBackups, window, cx| {
                this.navigate(NavSection::Backups, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavApkPatcher, window, cx| {
                this.navigate(NavSection::ApkPatcher, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSysmon, window, cx| {
                this.navigate(NavSection::Sysmon, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSettings, window, cx| {
                this.navigate(NavSection::Settings, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSetup, window, cx| {
                this.navigate(NavSection::Setup, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavHelpResources, window, cx| {
                this.navigate(NavSection::HelpResources, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadData, window, cx| {
                this.trigger_load(
                    this.active_mode,
                    this.active_region_mode,
                    this.include_asset_index,
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_collapsed = !this.sidebar_collapsed;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, window, cx| {
                this.toggle_theme(window, cx);
            }))
            .size_full()
            .bg(bg)
            .text_color(fg)
            .child(
                // Full-height workspace row: hide sidebar and status bar while first-time setup is active
                // so the wizard acts as a true first-run onboarding flow with no menu bypass.
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(!first_time_lock, |el| el.child(self.render_sidebar(cx)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .bg(bg)
                            .child(active_panel),
                    ),
            )
            .when(!first_time_lock, |el| el.child(self.render_status_bar(cx)))
    }
}
