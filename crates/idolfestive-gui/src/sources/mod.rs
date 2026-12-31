use crate::pill::Pill;
use idolfestive_core::{DataSourceMode, RegionInitMode};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    group_box::GroupBox,
    h_flex,
    radio::RadioGroup,
    scroll::ScrollableElement as _,

    v_flex,
};
use gpui_kit::*;

use crate::app_state::LoadStatus;

pub enum DataSourcesEvent {
    ModeSelected(DataSourceMode),
    RegionModeSelected(RegionInitMode),
    ReprobeRequested,
    OpenSettingsPaths,
}

pub struct DataSourcesPanel {
    selected_mode: DataSourceMode,
    selected_region: RegionInitMode,
    status: LoadStatus,
}

impl EventEmitter<DataSourcesEvent> for DataSourcesPanel {}

impl DataSourcesPanel {
    pub fn new(initial_mode: DataSourceMode, initial_region: RegionInitMode) -> Self {
        Self {
            selected_mode: initial_mode,
            selected_region: initial_region,
            status: LoadStatus::Loading { mode: initial_mode },
        }
    }

    pub fn set_status(
        &mut self,
        status: &LoadStatus,
        region_mode: RegionInitMode,
        cx: &mut Context<Self>,
    ) {
        self.selected_region = region_mode;
        match status {
            LoadStatus::Loading { mode } => {
                self.selected_mode = *mode;
                self.status = LoadStatus::Loading { mode: *mode };
            }
            LoadStatus::Loaded(snapshot) => {
                self.selected_mode = snapshot.paths.requested_mode;
                self.selected_region = snapshot.region_init_mode;
                self.status = LoadStatus::Loaded(snapshot.clone());
            }
            LoadStatus::Failed { mode, message } => {
                self.selected_mode = *mode;
                self.status = LoadStatus::Failed {
                    mode: *mode,
                    message: message.clone(),
                };
            }
        }
        cx.notify();
    }

    fn mode_to_ix(mode: DataSourceMode) -> Option<usize> {
        match mode {
            DataSourceMode::RealStatic => Some(0),
            DataSourceMode::SymlinkRef => Some(1),
            DataSourceMode::Auto => None,
        }
    }

    fn ix_to_mode(ix: usize) -> DataSourceMode {
        match ix {
            1 => DataSourceMode::SymlinkRef,
            _ => DataSourceMode::RealStatic,
        }
    }

    fn region_to_ix(mode: RegionInitMode) -> usize {
        match mode {
            RegionInitMode::All => 0,
            RegionInitMode::EnOnly => 1,
            RegionInitMode::JpOnly => 2,
        }
    }

    fn ix_to_region(ix: usize) -> RegionInitMode {
        match ix {
            1 => RegionInitMode::EnOnly,
            2 => RegionInitMode::JpOnly,
            _ => RegionInitMode::All,
        }
    }
}

impl Render for DataSourcesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < window.rem_size() * 68.0;

        let mode_radio = if compact {
            RadioGroup::vertical("data-source-mode-radio")
        } else {
            RadioGroup::horizontal("data-source-mode-radio")
        }
        .children([
            "Configured / local folders (Settings -> Data Paths)",
            "Symlink / reference read",
        ])
        .selected_index(Self::mode_to_ix(self.selected_mode))
        .on_change(cx.listener(|this, ix, _, cx| {
            let next = Self::ix_to_mode(*ix);
            if next != this.selected_mode {
                this.selected_mode = next;
                cx.notify();
                cx.emit(DataSourcesEvent::ModeSelected(next));
            }
        }));

        let deprecated_auto_notice = if self.selected_mode == DataSourceMode::Auto {
            Some(
                Alert::warning(
                    "sources-auto-deprecated",
                    "Auto path search for assets is deprecated. Manually configure your server directories in Settings -> Data Paths.",
                )
                .title("Auto path search deprecated"),
            )
        } else {
            None
        };

        let mode_selector = GroupBox::new()
            .id("sources-mode-selector")
            .title("Resolution strategy")
            .child(
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .children(deprecated_auto_notice)
                    .child(mode_radio)
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Auto path search is deprecated. Server files can live anywhere on disk: configure explicit folder locations in Settings -> Data Paths. Writable runtime databases (userdata.db, serverdata.db, serverstate.db, backup/) remain isolated in your configured database folder or workspace root."),
                    ),
            );

        let region_radio = if compact {
            RadioGroup::vertical("region-init-mode-radio")
        } else {
            RadioGroup::horizontal("region-init-mode-radio")
        }
        .children([
            "All detected regions (GL + JP)",
            "EN only (GL / en only)",
            "JP only (JP / ja strictly)",
        ])
        .selected_index(Some(Self::region_to_ix(self.selected_region)))
        .on_change(cx.listener(|this, ix, _, cx| {
            let next = Self::ix_to_region(*ix);
            if next != this.selected_region {
                this.selected_region = next;
                cx.notify();
                cx.emit(DataSourcesEvent::RegionModeSelected(next));
            }
        }));

        let region_selector = GroupBox::new()
            .id("sources-region-selector")
            .title("Regional backend initialization layer")
            .child(
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .child(region_radio)
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("EN only skips ko/zh and JP manifests and asset DBs for lower RAM and faster boot. JP only strictly requires assets/db/jp without falling back to GL."),
                    ),
            );

        let body: AnyElement = match &self.status {
            LoadStatus::Loading { mode } => div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(format!("Probing filesystem candidates in {} mode...", mode))
                .into_any_element(),
            LoadStatus::Failed { mode, message } => v_flex()
                .min_w_0()
                .gap_3()
                .child(
                    Alert::warning(
                        "sources-error",
                        format!(
                            "Required server directories were not found in the default workspace. Open Settings -> Data Paths to point IdolFestive to wherever your server files are located.\n\nResolver details: {}",
                            message
                        ),
                    )
                    .title(format!("Server data directories missing ({} mode)", mode)),
                )
                .child(
                    h_flex().gap_2().child(
                        Button::new("sources-open-settings-paths")
                            .primary()
                            .icon(IconName::Settings)
                            .label("Configure Paths in Settings")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(DataSourcesEvent::OpenSettingsPaths);
                            })),
                    ),
                )
                .into_any_element(),
            LoadStatus::Loaded(snap) => {
                let mut rows = v_flex().min_w_0().gap_1();
                for (row_ix, d) in snap.paths.decisions.iter().enumerate() {
                    let row_id = SharedString::from(format!(
                        "{}-{}-{}",
                        d.resource,
                        if d.accepted { "ok" } else { "skip" },
                        row_ix
                    ));
                    let badge = if d.accepted {
                        Pill::success().child("ACCEPT")
                    } else {
                        Pill::secondary().child("SKIP")
                    };
                    let path_display = match &d.link_target {
                        Some(target) => format!(
                            "{} -> {}",
                            d.candidate.display(),
                            target.display()
                        ),
                        None => d.candidate.display().to_string(),
                    };

                    rows = rows.child(
                        h_flex()
                            .id(ElementId::Name(row_id))
                            .min_w_0()
                            .overflow_hidden()
                            .items_start()
                            .gap_3()
                            .p_2()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(div().w_20().flex_shrink_0().child(badge))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_medium()
                                                    .truncate()
                                                    .child(d.resource.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(d.kind.to_string()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().foreground)
                                            .truncate()
                                            .child(path_display),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(d.reason.clone()),
                                    ),
                            ),
                    );
                }

                GroupBox::new()
                    .id("sources-decision-log")
                    .title(format!(
                        "Resolver decision log ({} checks, effective: {})",
                        snap.paths.decisions.len(),
                        snap.paths.effective_mode
                    ))
                    .child(rows)
                    .into_any_element()
            }
        };

        let reprobe_btn = if compact {
            Button::new("sources-recheck")
                .outline()
                .small()
                .icon(IconName::RefreshCw)
                .accessibility_label("Re-probe data sources")
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(DataSourcesEvent::ReprobeRequested);
                }))
        } else {
            Button::new("sources-recheck")
                .outline()
                .small()
                .icon(IconName::RefreshCw)
                .label("Re-probe")
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(DataSourcesEvent::ReprobeRequested);
                }))
        };

        v_flex()
            .id("sources-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_6()
            .gap_5()
            .child(
                h_flex()
                    .min_w_0()
                    .justify_between()
                    .items_start()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xl().font_semibold().child("Data sources"))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Switch between local static folders and symlink/reference read mode with full decision traces."),
                            ),
                    )
                    .child(div().flex_shrink_0().child(reprobe_btn)),
            )
            .child(mode_selector)
            .child(region_selector)
            .child(body)
    }
}
