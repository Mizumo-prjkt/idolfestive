use crate::pill::Pill;
use crate::app_state::{LoadStatus, RuntimeSnapshot};
use idolfestive_core::enums::CONTENT_TYPE_CARD;
pub use idolfestive_core::{
    CONTENT_TYPE_CATALOG, ContentTypeDoc, DELIVERABLE_ITEM_BUNDLES, DELIVERABLE_ITEM_PRESETS,
    DeliverableItemBundle, DeliverableItemPreset, content_type_doc, content_type_label,
    format_commas,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    group_box::GroupBox,
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    select::SelectItem,
    tab::{Tab, TabBar},

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum HelpResourcesEvent {
    PrefillPresent {
        content_type: i32,
        content_id: i32,
        amount: i32,
        label: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpResourcesTab {
    Guide,
    ContentTypes,
    ItemCatalog,
}

impl HelpResourcesTab {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::ContentTypes,
            2 => Self::ItemCatalog,
            _ => Self::Guide,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::Guide => 0,
            Self::ContentTypes => 1,
            Self::ItemCatalog => 2,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ContentTypeOption(pub ContentTypeDoc);

impl SelectItem for ContentTypeOption {
    type Value = i32;

    fn title(&self) -> SharedString {
        SharedString::from(format!("{} - {}", self.0.id, self.0.category))
    }

    fn value(&self) -> &Self::Value {
        &self.0.id
    }
}

pub fn content_type_options() -> Vec<ContentTypeOption> {
    CONTENT_TYPE_CATALOG
        .iter()
        .copied()
        .map(ContentTypeOption)
        .collect()
}

pub struct HelpResourcesPanel {
    active_tab: HelpResourcesTab,
    snapshot: Option<Arc<RuntimeSnapshot>>,
    search_input: Entity<InputState>,
    query: String,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HelpResourcesEvent> for HelpResourcesPanel {}

impl HelpResourcesPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search type ID, item name, table, or card ID...")
        });
        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_ascii_lowercase();
                cx.notify();
            }
        });

        Self {
            active_tab: HelpResourcesTab::Guide,
            snapshot: None,
            search_input,
            query: String::new(),
            _subscriptions: vec![sub],
        }
    }

    pub fn set_status(&mut self, status: &LoadStatus, cx: &mut Context<Self>) {
        if let LoadStatus::Loaded(snap) = status {
            self.snapshot = Some(snap.clone());
            cx.notify();
        }
    }

    pub fn open_tab(&mut self, tab: HelpResourcesTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        cx.notify();
    }

    fn render_guide(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let steps: [(&str, &str); 7] = [
            (
                "1. Pick data sources and regional layer",
                "Open Data Sources to choose Auto (local folder with reference fallback), Symlink / reference read, or strict Real static folder. Choose EN only (GL) for fastest boot and lowest RAM on low-end PCs, or All detected regions.",
            ),
            (
                "2. Configure Offline USB CDN & Missing-Asset Failsafe",
                "Open Settings -> External asset CDN. Leave OFF to serve assets straight from your local 22 GB sifas-*-cdn-assets-*.tar archive over USB. Toggle Missing-asset CDN failsafe ON if you want missing local packs (for example absent JP assets) redirected to a trusted CDN, or leave OFF to strictly return 404 locally.",
            ),
            (
                "3. Patch your APK and enable ADB USB tunnel",
                "Use APK Patcher to point your SIFAS APK at http://localhost:8080 (with zipalign and apksigner). Then open ADB & Devices, select your USB phone, enable auto-reverse on start, and apply reverse tcp:8080 -> tcp:8080 so the phone runs completely offline with Wi-Fi disabled.",
            ),
            (
                "4. Start the Rust server and check readiness",
                "Open Overview to verify the Offline Independence checklist (green PASS badges) and click Start server. Watch live RSS memory and startup phase timings directly from Overview.",
            ),
            (
                "5. Manage accounts, properties, presents, and backups",
                "Open Accounts to create/delete accounts, edit profile/rank/currencies directly, or send items to the Present Box. Use the Content Types and Deliverable Items tabs here to find verified master IDs and load them into Accounts in one click. Use Backups for WAL-safe SQLite snapshots.",
            ),
            (
                "6. Secure Web Admin with Argon2id (CLI or Desktop GUI)",
                "The browser Web Admin (/webui/admin/) stays locked until you set credentials via Settings -> Web Admin Security (Argon2id) or CLI (idolfestive --set-webadmin-password). Passwords use Argon2id v0x13 hashing and cannot be initialized or reset over HTTP.",
            ),
            (
                "7. Diagnose client stalls or errors",
                "Open HTTP Traffic to inspect every signed KLab RPC, client IP, status code, and latency. Open Process & IRQ to check host process RSS and Linux interrupt rates.",
            ),
        ];

        let shortcuts: [(&str, &str); 13] = [
            ("Ctrl+1 .. Ctrl+0", "Switch between primary navigation panels"),
            ("Ctrl+L", "Open Runtime Logs (Server, GUI, ADB, System)"),
            ("Ctrl+H", "Open Help & Resources"),
            ("Ctrl+R", "Reload workspace snapshot and re-probe data sources"),
            ("Ctrl+B", "Collapse or expand the left navigation sidebar"),
            ("Ctrl+Shift+T", "Toggle Light and Dark themes"),
            ("Escape", "Dismiss any open dropdown, dialog, or alert modal"),
            ("idolfestive --generate-keys", "Generate your own private RSA keypair (privatekey.pem + publickey.pem)"),
            ("idolfestive --set-webadmin-password", "Set or reset the Argon2id Web Admin password from CLI"),
            ("idolfestive --ban-user <ID> --ban-duration 24h", "Suspend or unban an account directly via CLI (HTTP 403 Caution)"),
            ("docs/android-bridge-apk.md", "Slim Rust libIdolFestive.so bridge, fastest-link race, and APK patching"),
            ("docs/android-termux.md", "Running idolfestive on Android with Termux + Termux:API"),
            ("docs/OFFLINE_USB_GUIDE.md", "Full offline USB + zero-extraction .tar handbook"),
        ];

        let glossary: [(&str, &str); 6] = [
            (
                "Present Box: Category vs. Item ID",
                "Every gift has a Category (Star Gems, Card, Ticket, Show Candy) and an Item ID. Currencies (Star Gems, Gold, Card EXP, Member Coins) need no Item ID and always use 0 automatically. Specific items and cards use IDs from the Deliverable Items tab, where clicking Load in Accounts fills every field for you.",
            ),
            (
                "Asset slice delivery mode (CDN partial file capability)",
                "SIFAS stores many assets as byte ranges inside larger packs. Use mapped_file (auto-selected) for Local Offline CDN so the server slices directly from your .tar archive or folder. Use nothing (auto-selected) for external HTTP(S) asset mirrors so the server proxies byte ranges safely.",
            ),
            (
                "USB Offline (localhost:8080) vs. Wi-Fi LAN",
                "For USB play without Wi-Fi, patch the APK to http://localhost:8080 and enable ADB reverse tcp:8080 -> tcp:8080. For Wi-Fi play on the same router, patch the APK to http://<your-PC-LAN-IP>:8080 and make sure your PC firewall allows TCP port 8080.",
            ),
            (
                "Rust Bridge .so & Live Switcher (127.0.0.1:18088/_bridge/)",
                "Enabling Rust bridge .so in APK Patcher strips the 348 MiB legacy zip and replaces Go libIdolFestive.so with our slim Rust interceptor. It races all configured links concurrently (fastest responder wins), shows an Android Toast on connect, emits a native HTTP 403 Server Connection Lost popup if all links go down, and lets you switch servers live at http://127.0.0.1:18088/_bridge/.",
            ),
            (
                "User-Owned RSA Keypair (privatekey.pem)",
                "Click Generate Own Private Keypair in APK Patcher (or run idolfestive --generate-keys) so your server does not use the public reference key. Re-patch your APK once with Embed server publickey.pem enabled, and copy the same privatekey.pem + publickey.pem to Termux if you run servers on multiple devices.",
            ),
            (
                "Assets returning 404 or stuck downloading?",
                "Check Overview -> Offline & USB independence check. If you only have GL packs locally and a JP asset is requested, turn ON Settings -> Missing-asset CDN failsafe. If using a local .tar archive, keep External asset CDN OFF and Asset slice delivery mode on mapped_file.",
            ),
        ];

        v_flex()
            .min_w_0()
            .gap_4()
            .child(
                GroupBox::new()
                    .id("help-glossary-troubleshooting")
                    .title("Common settings explained & troubleshooting")
                    .child(
                        v_flex().min_w_0().gap_2().children(
                            glossary.iter().enumerate().map(|(idx, (title, body))| {
                                v_flex()
                                    .id(("guide-glossary", idx))
                                    .min_w_0()
                                    .p_3()
                                    .gap_1()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.background)
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child(*title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(*body),
                                    )
                            }),
                        ),
                    ),
            )
            .child(
                GroupBox::new()
                    .id("help-workflow-guide")
                    .title("Quick start workflow")
                    .child(
                        v_flex().min_w_0().gap_2().children(
                            steps.iter().enumerate().map(|(idx, (title, body))| {
                                v_flex()
                                    .id(("guide-step", idx))
                                    .min_w_0()
                                    .p_3()
                                    .gap_1()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.background)
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child(*title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(*body),
                                    )
                            }),
                        ),
                    ),
            )
            .child(
                GroupBox::new()
                    .id("help-shortcuts-box")
                    .title("Keyboard shortcuts & documentation")
                    .child(
                        v_flex().min_w_0().gap_1().children(
                            shortcuts.iter().enumerate().map(|(idx, (key, desc))| {
                                h_flex()
                                    .id(("guide-shortcut", idx))
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_start()
                                    .gap_2()
                                    .p_2()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .font_medium()
                                            .text_color(theme.foreground)
                                            .child(*key),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(*desc),
                                    )
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_content_types(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let q = &self.query;
        let filtered: Vec<&ContentTypeDoc> = CONTENT_TYPE_CATALOG
            .iter()
            .filter(|c| {
                q.is_empty()
                    || c.id.to_string().contains(q)
                    || c.category.to_ascii_lowercase().contains(q)
                    || c.enum_name.to_ascii_lowercase().contains(q)
                    || c.id_rule.to_ascii_lowercase().contains(q)
                    || c.master_table.to_ascii_lowercase().contains(q)
            })
            .collect();

        v_flex()
            .min_w_0()
            .gap_4()
            .child(
                GroupBox::new()
                    .id("help-member-formulas")
                    .title("Per-member ID formulas (mu's 1-9, Aqours 101-109, Nijigasaki 201-212)")
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.foreground)
                                    .child("Type 12 | Memorial Piece = 8000 + member_id | Memento Piece = 18000 + member_id | Signed Board = 28000 + member_id"),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.foreground)
                                    .child("Type 21 | Channel Exchange Ticket = 50000 + member_id (e.g. Honoka = 50001, Maki = 50006, Lanzhu = 50212)"),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Note: Content type IDs 2, 11, 18, 22 are unassigned in SIFAS; 14 (GiftBox) and 29 (MiningBooster) are unused in masterdata.db."),
                            ),
                    ),
            )
            .child(
                GroupBox::new()
                    .id("help-content-types-table")
                    .title(format!(
                        "Deliverable content_type table ({} of {} active types)",
                        filtered.len(),
                        CONTENT_TYPE_CATALOG.len()
                    ))
                    .child(
                        v_flex().min_w_0().gap_2().children(filtered.into_iter().map(|c| {
                            v_flex()
                                .id(("ctype-doc", c.id as usize))
                                .min_w_0()
                                .overflow_hidden()
                                .p_3()
                                .gap_1()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.background)
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .justify_between()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            h_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div().flex_shrink_0().child(
                                                        Pill::primary().small().child(
                                                            SharedString::from(format!(
                                                                "Type {} (0x{:02x})",
                                                                c.id, c.id
                                                            )),
                                                        ),
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .text_color(theme.foreground)
                                                        .truncate()
                                                        .child(c.category),
                                                ),
                                        )
                                        .child(
                                            div().flex_shrink_0().child(
                                                Pill::secondary()
                                                    .small()
                                                    .child(SharedString::from(c.storage_note)),
                                            ),
                                        ),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(format!("{}  |  Table: {}", c.enum_name, c.master_table)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.foreground)
                                        .child(format!("content_id rule: {}", c.id_rule)),
                                )
                        })),
                    ),
            )
            .into_any_element()
    }

    fn render_item_catalog(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let q = &self.query;
        let filtered_presets: Vec<&DeliverableItemPreset> = DELIVERABLE_ITEM_PRESETS
            .iter()
            .filter(|item| {
                q.is_empty()
                    || item.name.to_ascii_lowercase().contains(q)
                    || item.group.to_ascii_lowercase().contains(q)
                    || item.note.to_ascii_lowercase().contains(q)
                    || item.content_type.to_string().contains(q)
                    || item.content_id.to_string().contains(q)
            })
            .collect();

        let mut root = v_flex().min_w_0().gap_4().child(
            GroupBox::new()
                .id("help-verified-presets")
                .title(format!(
                    "Verified deliverable items ({} of {})",
                    filtered_presets.len(),
                    DELIVERABLE_ITEM_PRESETS.len()
                ))
                .child(v_flex().min_w_0().gap_2().children(
                    filtered_presets.into_iter().enumerate().map(|(ix, item)| {
                        let ct = item.content_type;
                        let cid = item.content_id;
                        let amt = item.suggested_amount;
                        let title = item.name.to_string();
                        h_flex()
                            .id(("preset-item", ix))
                            .min_w_0()
                            .flex_wrap()
                            .overflow_hidden()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .p_3()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div().flex_shrink_0().child(
                                                    Pill::secondary()
                                                        .small()
                                                        .child(SharedString::from(item.group)),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_medium()
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(item.name),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(format!(
                                                "type={} | id={} | default x{}",
                                                ct,
                                                cid,
                                                format_commas(amt)
                                            )),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(item.note),
                                    ),
                            )
                            .child(
                                div().flex_shrink_0().child(
                                    Button::new(("send-preset-btn", ix))
                                        .outline()
                                        .small()
                                        .icon(IconName::Gift)
                                        .label("Load in Accounts")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(HelpResourcesEvent::PrefillPresent {
                                                content_type: ct,
                                                content_id: cid,
                                                amount: amt,
                                                label: title.clone(),
                                            });
                                        })),
                                ),
                            )
                    }),
                )),
        );

        if let Some(snap) = self.snapshot.as_ref() {
            let matching_cards: Vec<_> = snap
                .catalog
                .cards
                .iter()
                .filter(|c| {
                    q.is_empty()
                        || c.id.to_string().contains(q)
                        || c.member_name.to_ascii_lowercase().contains(q)
                        || rarity_str(c.rarity).to_ascii_lowercase().contains(q)
                })
                .collect();
            let shown = matching_cards.len().min(30);
            root = root.child(
                GroupBox::new()
                    .id("help-live-cards")
                    .title(format!(
                        "Live masterdata.db cards (showing {} of {} matches, Type 3)",
                        shown,
                        matching_cards.len()
                    ))
                    .child(v_flex().min_w_0().gap_1().children(
                        matching_cards.into_iter().take(30).map(|card| {
                            let cid = card.id;
                            let rarity = rarity_str(card.rarity);
                            let label = format!("{} ({})", card.member_name, rarity);
                            h_flex()
                                .id(("live-card-send", cid as usize))
                                .min_w_0()
                                .justify_between()
                                .items_center()
                                .gap_3()
                                .p_2()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div().flex_shrink_0().child(
                                                Pill::secondary()
                                                    .small()
                                                    .child(SharedString::from(rarity)),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .font_family(theme.mono_font_family.clone())
                                                .text_color(theme.muted_foreground)
                                                .child(cid.to_string()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_sm()
                                                .text_color(theme.foreground)
                                                .truncate()
                                                .child(card.member_name.clone()),
                                        ),
                                )
                                .child(
                                    div().flex_shrink_0().child(
                                        Button::new(("send-card-btn", cid as usize))
                                            .ghost()
                                            .small()
                                            .icon(IconName::Gift)
                                            .label("Load")
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(HelpResourcesEvent::PrefillPresent {
                                                    content_type: CONTENT_TYPE_CARD,
                                                    content_id: cid,
                                                    amount: 1,
                                                    label: label.clone(),
                                                });
                                            })),
                                    ),
                                )
                        }),
                    )),
            );
        }

        root.into_any_element()
    }
}

fn rarity_str(r: i32) -> &'static str {
    match r {
        10 => "R",
        20 => "SR",
        30 => "UR",
        _ => "Card",
    }
}

impl Render for HelpResourcesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < window.rem_size() * 72.0;
        let show_search = self.active_tab != HelpResourcesTab::Guide;

        let body = match self.active_tab {
            HelpResourcesTab::Guide => self.render_guide(cx),
            HelpResourcesTab::ContentTypes => self.render_content_types(cx),
            HelpResourcesTab::ItemCatalog => self.render_item_catalog(cx),
        };

        let muted_fg = cx.theme().muted_foreground;

        v_flex()
            .id("help-resources-scroll")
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
                    .child(div().text_xl().font_semibold().child("Help & Resources"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted_fg)
                            .child("Software handbook, verified SIFAS content_type definitions, and one-click Present Box item IDs from masterdata.db."),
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
                        TabBar::new("help-resources-tabs")
                            .segmented()
                            .selected_index(self.active_tab.to_ix())
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.active_tab = HelpResourcesTab::from_ix(*ix);
                                cx.notify();
                            }))
                            .child(Tab::new().label("Software Guide"))
                            .child(Tab::new().label("Content Types"))
                            .child(Tab::new().label("Deliverable Items")),
                    )
                    .when(show_search, |el| {
                        el.child(
                            div()
                                .when(compact, |d| d.w_full())
                                .when(!compact, |d| d.w_72())
                                .child(
                                    Input::new(&self.search_input)
                                        .small()
                                        .prefix(Icon::new(IconName::Search))
                                        .cleanable(true),
                                ),
                        )
                    }),
            )
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CONTENT_TYPE_CATALOG, DELIVERABLE_ITEM_BUNDLES, DELIVERABLE_ITEM_PRESETS, content_type_doc,
        content_type_label, format_commas,
    };
    use idolfestive_core::enums::{CONTENT_TYPE_CARD, CONTENT_TYPE_GAME_MONEY, CONTENT_TYPE_SNS_COIN};

    #[test]
    fn content_type_catalog_uses_real_sifas_ids() {
        assert_eq!(content_type_label(CONTENT_TYPE_SNS_COIN), "Star Gems (Free)");
        assert_eq!(content_type_label(CONTENT_TYPE_GAME_MONEY), "Gold (G)");
        assert_eq!(content_type_label(CONTENT_TYPE_CARD), "School Idol Cards");
        assert!(content_type_doc(2).is_none());
        assert_eq!(CONTENT_TYPE_CATALOG.len(), 27);
        assert!(DELIVERABLE_ITEM_PRESETS.len() >= 200);
        assert!(
            DELIVERABLE_ITEM_PRESETS
                .iter()
                .all(|p| content_type_doc(p.content_type).is_some() && p.suggested_amount > 0)
        );
        assert!(!DELIVERABLE_ITEM_BUNDLES.is_empty());
        assert!(DELIVERABLE_ITEM_BUNDLES.iter().all(|b| {
            !b.items.is_empty()
                && b.items
                    .iter()
                    .all(|e| content_type_doc(e.content_type).is_some() && e.amount > 0)
        }));
    }

    #[test]
    fn format_commas_formats_large_numbers_cleanly() {
        assert_eq!(format_commas(0), "0");
        assert_eq!(format_commas(50_000), "50,000");
        assert_eq!(format_commas(1_000_000_000), "1,000,000,000");
        assert_eq!(format_commas(-12_345), "-12,345");
    }
}
