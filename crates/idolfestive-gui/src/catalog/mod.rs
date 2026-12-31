use crate::pill::Pill;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    description_list::{DescriptionItem, DescriptionList},
    group_box::GroupBox,
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app_state::{LoadStatus, RuntimeSnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CatalogTab {
    Members,
    Cards,
    Lives,
    Economy,
}

impl CatalogTab {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::Cards,
            2 => Self::Lives,
            3 => Self::Economy,
            _ => Self::Members,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::Members => 0,
            Self::Cards => 1,
            Self::Lives => 2,
            Self::Economy => 3,
        }
    }
}

const MAX_VISIBLE_ROWS: usize = 80;

pub struct CatalogPanel {
    active_tab: CatalogTab,
    search_input: Entity<InputState>,
    query: String,
    status: LoadStatus,
    _subscriptions: Vec<Subscription>,
}

impl CatalogPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by name or numeric ID"));
        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_ascii_lowercase();
                cx.notify();
            }
        });
        Self {
            active_tab: CatalogTab::Members,
            search_input,
            query: String::new(),
            status: LoadStatus::Loading {
                mode: idolfestive_core::DataSourceMode::RealStatic,
            },
            _subscriptions: vec![sub],
        }
    }

    pub fn set_status(&mut self, status: &LoadStatus, cx: &mut Context<Self>) {
        match status {
            LoadStatus::Loading { mode } => {
                self.status = LoadStatus::Loading { mode: *mode };
            }
            LoadStatus::Loaded(snapshot) => {
                self.status = LoadStatus::Loaded(snapshot.clone());
            }
            LoadStatus::Failed { mode, message } => {
                self.status = LoadStatus::Failed {
                    mode: *mode,
                    message: message.clone(),
                };
            }
        }
        cx.notify();
    }

    fn rarity_label(rarity: i32) -> &'static str {
        match rarity {
            30 => "UR",
            20 => "SR",
            10 => "R",
            _ => "Other",
        }
    }

    fn render_table_content(
        &self,
        snap: &RuntimeSnapshot,
        compact: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let q = &self.query;
        match self.active_tab {
            CatalogTab::Members => {
                let filtered: Vec<_> = snap
                    .catalog
                    .members
                    .iter()
                    .filter(|m| {
                        q.is_empty()
                            || m.name.to_ascii_lowercase().contains(q)
                            || m.id.to_string().contains(q)
                    })
                    .collect();
                if filtered.is_empty() {
                    return self.render_empty("No members match the current filter.", cx);
                }
                let mut list = v_flex().min_w_0().gap_1();
                for m in filtered.iter().take(MAX_VISIBLE_ROWS) {
                    list = list.child(
                        h_flex()
                            .id(("member-row", m.id as usize))
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .p_2()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .w_12()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!("#{}", m.id)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .font_medium()
                                            .truncate()
                                            .child(m.name.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!("Birthday {:02}/{:02}", m.birth_month, m.birth_day)),
                                    )
                                    .child(Pill::secondary().small().child(format!("{} cards", m.card_count))),
                            ),
                    );
                }
                list.into_any_element()
            }
            CatalogTab::Cards => {
                let filtered: Vec<_> = snap
                    .catalog
                    .cards
                    .iter()
                    .filter(|c| {
                        q.is_empty()
                            || c.member_name.to_ascii_lowercase().contains(q)
                            || c.id.to_string().contains(q)
                            || Self::rarity_label(c.rarity)
                                .to_ascii_lowercase()
                                .contains(q)
                    })
                    .collect();
                if filtered.is_empty() {
                    return self.render_empty("No cards match the current filter.", cx);
                }
                let total = filtered.len();
                let mut list = v_flex().min_w_0().gap_1();
                for c in filtered.iter().take(MAX_VISIBLE_ROWS) {
                    list = list.child(
                        h_flex()
                            .id(("card-row", c.id as usize))
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .p_2()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .w_24()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .child(c.id.to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .font_medium()
                                            .truncate()
                                            .child(c.member_name.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .child(Pill::secondary().small().child(Self::rarity_label(c.rarity)))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!("Slots: {}", c.passive_slots)),
                                    ),
                            ),
                    );
                }
                if total > MAX_VISIBLE_ROWS {
                    list = list.child(
                        div()
                            .pt_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "Showing {} of {} matching cards. Narrow the filter to inspect specific entries.",
                                MAX_VISIBLE_ROWS, total
                            )),
                    );
                }
                list.into_any_element()
            }
            CatalogTab::Lives => {
                let filtered: Vec<_> = snap
                    .catalog
                    .lives
                    .iter()
                    .filter(|l| {
                        q.is_empty()
                            || l.name.to_ascii_lowercase().contains(q)
                            || l.live_id.to_string().contains(q)
                    })
                    .collect();
                if filtered.is_empty() {
                    return self.render_empty("No live songs match the current filter.", cx);
                }
                let total = filtered.len();
                let mut list = v_flex().min_w_0().gap_1();
                for l in filtered.iter().take(MAX_VISIBLE_ROWS) {
                    list = list.child(
                        h_flex()
                            .id(("live-row", l.live_id as usize))
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .p_2()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .w_16()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .child(l.live_id.to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .font_medium()
                                            .truncate()
                                            .child(l.name.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .child(Pill::secondary().small().child(if l.is_2d { "2D" } else { "3D" }))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!("{} charts", l.difficulty_count)),
                                    ),
                            ),
                    );
                }
                if total > MAX_VISIBLE_ROWS {
                    list = list.child(
                        div()
                            .pt_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "Showing {} of {} matching songs.",
                                MAX_VISIBLE_ROWS, total
                            )),
                    );
                }
                list.into_any_element()
            }
            CatalogTab::Economy => {
                let stats = DescriptionList::horizontal()
                    .columns(if compact { 1 } else { 2 })
                    .bordered(true)
                    .child(DescriptionItem::new("Gacha banners").value(snap.catalog.gachas.len().to_string()))
                    .child(DescriptionItem::new("Trade shops").value(snap.catalog.trade_count.to_string()))
                    .child(DescriptionItem::new("Trade products").value(snap.catalog.trade_product_count.to_string()))
                    .child(DescriptionItem::new("Missions").value(snap.catalog.mission_count.to_string()))
                    .child(DescriptionItem::new("Training trees").value(snap.catalog.training_tree_count.to_string()))
                    .child(DescriptionItem::new("NG word entries").value(snap.catalog.ng_word_count.to_string()))
                    .child(DescriptionItem::new("Asset metapacks").value(if snap.catalog.assets_indexed {
                        snap.catalog.asset_metapacks.to_string()
                    } else {
                        "Not indexed yet (run from Overview)".into()
                    }))
                    .child(DescriptionItem::new("Asset packs").value(if snap.catalog.assets_indexed {
                        snap.catalog.asset_packs.to_string()
                    } else {
                        "Not indexed yet".into()
                    }));

                let mut banners = v_flex().min_w_0().gap_1();
                for g in &snap.catalog.gachas {
                    banners = banners.child(
                        h_flex()
                            .id(("gacha-row", g.gacha_master_id as usize))
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .p_2()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .w_20()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .child(g.gacha_master_id.to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .font_medium()
                                            .truncate()
                                            .child(g.title.clone()),
                                    ),
                            )
                            .child(
                                div().flex_shrink_0().child(
                                    Pill::secondary().small().child(format!(
                                        "{} draws, {} pools",
                                        g.draw_count, g.group_count
                                    )),
                                ),
                            ),
                    );
                }

                v_flex()
                    .min_w_0()
                    .gap_4()
                    .child(
                        GroupBox::new()
                            .id("catalog-economy-stats")
                            .title("Loaded serverdata and masterdata counts")
                            .child(stats),
                    )
                    .child(
                        GroupBox::new()
                            .id("catalog-gacha-banners")
                            .title("Active gacha banners (s_gacha)")
                            .child(banners),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_empty(&self, msg: &'static str, cx: &Context<Self>) -> AnyElement {
        div()
            .p_6()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(msg)
            .into_any_element()
    }
}

impl Render for CatalogPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < window.rem_size() * 68.0;
        let content: AnyElement = match &self.status {
            LoadStatus::Loaded(snap) => self.render_table_content(snap, compact, cx),
            LoadStatus::Loading { .. } => div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Waiting for masterdata load...")
                .into_any_element(),
            LoadStatus::Failed { message, .. } => v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(cx.theme().warning_foreground)
                        .child("Server directories not configured. Open Settings -> Data Paths to point IdolFestive to where your server files are stored."),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(message.clone()),
                )
                .into_any_element(),
        };

        let show_search = self.active_tab != CatalogTab::Economy;

        v_flex()
            .id("catalog-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_6()
            .gap_5()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_xl().font_semibold().child("Catalog"))
                    .child(
                        div()
                            .min_w_0()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Inspect real masterdata tables resolved through the active locale dictionary."),
                    ),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        TabBar::new("catalog-tabs")
                            .segmented()
                            .selected_index(self.active_tab.to_ix())
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.active_tab = CatalogTab::from_ix(*ix);
                                cx.notify();
                            }))
                            .child(Tab::new().label("Members"))
                            .child(Tab::new().label("Cards"))
                            .child(Tab::new().label("Lives"))
                            .child(Tab::new().label("Economy & assets")),
                    )
                    .when(show_search, |this| {
                        this.child(
                            div()
                                .when(compact, |d| d.w_full())
                                .when(!compact, |d| d.w_64())
                                .child(
                                    Input::new(&self.search_input)
                                        .small()
                                        .prefix(Icon::new(IconName::Search))
                                        .cleanable(true),
                                ),
                        )
                    }),
            )
            .child(content)
    }
}
