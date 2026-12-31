use clap::Parser;
use idolfestive_core::{DataSourceMode, RegionInitMode};
use idolfestive_gui::app_state::{GuiLaunchOptions, load_runtime_snapshot};
use idolfestive_gui::pill::apply_dark_theme_fixes;
use idolfestive_gui::shell::{
    ControlPanelShell, NavAccounts, NavAdb, NavApkPatcher, NavBackups, NavCatalog, NavEvents,
    NavHelpResources, NavLogs, NavNotices, NavOverview, NavSettings, NavSources, NavSysmon,
    NavTraffic, ReloadData, ToggleSidebar, ToggleTheme,
};
use gpui_kit::{
    AppContext as _, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

const APP_ID: &str = "io.idolfestive.gui";
const APP_ICON_PNG: &[u8] = include_bytes!("../../../packaging/icons/idolfestive-128.png");

fn load_window_icon() -> Option<Arc<image::RgbaImage>> {
    image::load_from_memory_with_format(APP_ICON_PNG, image::ImageFormat::Png)
        .ok()
        .map(|img| Arc::new(img.to_rgba8()))
}

#[derive(Parser, Debug)]
#[command(
    name = "idolfestive-gui",
    version,
    about = "GPUI desktop control panel for IdolFestive Rust private server"
)]
struct Cli {
    /// Initial data source resolution strategy: real (configured folders, default), symlink, or auto (deprecated)
    #[arg(long, default_value = "real")]
    data_mode: DataSourceMode,

    /// Regional backend initialization layer: all, en, or jp
    #[arg(long, default_value = "all")]
    region_mode: RegionInitMode,

    /// Workspace directory where writable files (config.json, userdata.db) live
    #[arg(long, default_value = ".")]
    workspace_root: PathBuf,

    /// Optional explicit path to an external read-only data tree
    #[arg(long)]
    reference_root: Option<PathBuf>,

    /// Run headless snapshot load check against real data and exit without opening a window
    #[arg(long, default_value_t = false)]
    check_snapshot: bool,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let workspace_root = std::fs::canonicalize(&cli.workspace_root).unwrap_or(cli.workspace_root);
    let options = GuiLaunchOptions::new(
        workspace_root,
        cli.reference_root,
        cli.data_mode,
        cli.region_mode,
    );

    if cli.check_snapshot {
        let snap = load_runtime_snapshot(&options, cli.data_mode, cli.region_mode, false)?;
        println!(
            "idolfestive-gui snapshot OK: effective_mode={} region_mode={} regions={} locales={} members={} cards={} lives={} users={} load_ms={:.1}",
            snap.paths.effective_mode,
            snap.region_init_mode,
            snap.region_reports.len(),
            snap.locales.locales.len(),
            snap.catalog.members.len(),
            snap.catalog.cards.len(),
            snap.catalog.lives.len(),
            snap.users.len(),
            snap.total_load_ms,
        );
        return Ok(());
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            cx.set_app_identity(APP_ID, "IdolFestive Control Panel");
            gpui_kit::init(cx);
            apply_dark_theme_fixes(cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-1", NavOverview, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-2", NavSources, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-3", NavTraffic, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-4", NavAdb, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-5", NavCatalog, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-6", NavAccounts, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-7", NavBackups, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-8", NavApkPatcher, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-9", NavSysmon, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-0", NavSettings, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-h", NavHelpResources, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-n", NavNotices, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-e", NavEvents, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-l", NavLogs, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-r", ReloadData, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-b", ToggleSidebar, Some("ControlPanelShell")),
                KeyBinding::new("ctrl-shift-t", ToggleTheme, Some("ControlPanelShell")),
            ]);

            let bounds = Bounds::centered(None, size(px(1200.), px(780.)), cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("IdolFestive Control Panel".into()),
                    ..Default::default()
                }),
                app_id: Some(APP_ID.to_string()),
                icon: load_window_icon(),
                window_min_size: Some(size(px(900.), px(600.))),
                ..Default::default()
            };

            let launch = options.clone();
            let _ = gpui_kit::open_window(window_options, cx, move |window, cx| {
                cx.new(|cx| ControlPanelShell::new(launch, window, cx))
            });
            cx.activate(true);
        });

    Ok(())
}
