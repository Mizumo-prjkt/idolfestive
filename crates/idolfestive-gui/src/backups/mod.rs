use crate::pill::Pill;
use crate::app_state::{LoadStatus, RuntimeSnapshot};
use idolfestive_core::RegionInitMode;
use idolfestive_userdata::{
    BackupManifest, BackupVerification, create_workspace_backup, delete_workspace_backup,
    list_workspace_backups, restore_workspace_backup, verify_workspace_backup,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariant, ButtonVariants as _},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement as _,

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Copy)]
pub enum BackupsEvent {
    Restored,
}

pub struct BackupsPanel {
    snapshot: Option<Arc<RuntimeSnapshot>>,
    load_error: Option<String>,
    backups: Vec<BackupManifest>,
    verifications: HashMap<String, BackupVerification>,
    label_input: Entity<InputState>,
    busy: bool,
    worker_task: Option<Task<()>>,
}

impl EventEmitter<BackupsEvent> for BackupsPanel {}

impl BackupsPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let label_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Optional snapshot label (e.g. before-event)")
        });
        Self {
            snapshot: None,
            load_error: None,
            backups: Vec::new(),
            verifications: HashMap::new(),
            label_input,
            busy: false,
            worker_task: None,
        }
    }

    pub fn set_status(&mut self, status: &LoadStatus, cx: &mut Context<Self>) {
        match status {
            LoadStatus::Loading { .. } => {
                self.load_error = None;
            }
            LoadStatus::Loaded(snap) => {
                self.snapshot = Some(snap.clone());
                self.load_error = None;
                self.reload_backup_list();
            }
            LoadStatus::Failed { message, .. } => {
                self.snapshot = None;
                self.load_error = Some(message.clone());
                self.backups.clear();
            }
        }
        cx.notify();
    }

    fn reload_backup_list(&mut self) {
        let Some(snap) = self.snapshot.as_ref() else {
            return;
        };
        if let Ok(list) = list_workspace_backups(&snap.paths.backup_dir) {
            self.backups = list;
        }
    }

    fn create_snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let label_raw = self.label_input.read(cx).value().trim().to_string();
        let label = if label_raw.is_empty() {
            None
        } else {
            Some(label_raw)
        };
        let paths = snap.paths.clone();
        let region_mode: RegionInitMode = snap.region_init_mode;
        self.busy = true;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    create_workspace_backup(&paths, label.as_deref(), region_mode)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(manifest) => {
                        this.label_input
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.reload_backup_list();
                        window.push_notification(
                            Notification::success(format!(
                                "Created {} ({} files, {:.1} KiB)",
                                manifest.snapshot_id,
                                manifest.files.len(),
                                manifest.total_bytes as f64 / 1024.0
                            ))
                            .title("Snapshot saved"),
                            cx,
                        );
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(err.to_string()).title("Snapshot failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn verify_snapshot(&mut self, snapshot_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let backup_dir = snap.paths.backup_dir.clone();
        self.busy = true;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let id_for_bg = snapshot_id.clone();
            let res = cx
                .background_spawn(async move { verify_workspace_backup(&backup_dir, &id_for_bg) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(report) => {
                        let valid = report.valid;
                        let checked = report.checked_files;
                        let errs = report.errors.join("; ");
                        this.verifications.insert(snapshot_id.clone(), report);
                        if valid {
                            window.push_notification(
                                Notification::success(format!(
                                    "{}: all {} file SHA-1 checksums verified",
                                    snapshot_id, checked
                                ))
                                .title("Integrity OK"),
                                cx,
                            );
                        } else {
                            window.push_notification(
                                Notification::error(format!("{}: {}", snapshot_id, errs))
                                    .title("Checksum mismatch"),
                                cx,
                            );
                        }
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(err.to_string()).title("Verification error"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn confirm_restore(&mut self, snapshot_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        let id_desc = snapshot_id.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let sid = snapshot_id.clone();
            dialog
                .confirm()
                .title("Restore workspace snapshot?")
                .description(format!(
                    "Restore '{}' into the workspace? An automatic pre-restore safety backup will be created first, and live SQLite databases will be replaced.",
                    id_desc
                ))
                .ok_text("Restore")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .on_ok(move |_, window, cx| {
                    let _ = entity.update(cx, |panel, cx| {
                        panel.execute_restore(sid.clone(), window, cx);
                    });
                    true
                })
        });
    }

    fn execute_restore(&mut self, snapshot_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let paths = snap.paths.clone();
        self.busy = true;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let sid = snapshot_id.clone();
            let res = cx
                .background_spawn(async move { restore_workspace_backup(&paths, &sid) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(report) => {
                        this.reload_backup_list();
                        window.push_notification(
                            Notification::success(format!(
                                "Restored {} ({} files). Safety copy: {}",
                                report.restored_snapshot_id,
                                report.restored_files.len(),
                                report.safety_backup_id
                            ))
                            .title("Snapshot restored"),
                            cx,
                        );
                        cx.emit(BackupsEvent::Restored);
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(err.to_string()).title("Restore failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn confirm_delete(&mut self, snapshot_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        let id_desc = snapshot_id.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let sid = snapshot_id.clone();
            dialog
                .confirm()
                .title("Delete snapshot permanently?")
                .description(format!(
                    "Delete backup directory '{}'? This removes its SQLite copies and manifest from disk.",
                    id_desc
                ))
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .on_ok(move |_, window, cx| {
                    let _ = entity.update(cx, |panel, cx| {
                        if let Some(snap) = panel.snapshot.as_ref() {
                            match delete_workspace_backup(&snap.paths.backup_dir, &sid) {
                                Ok(()) => {
                                    panel.verifications.remove(&sid);
                                    panel.reload_backup_list();
                                    window.push_notification(
                                        Notification::info(format!("Deleted {}", sid)),
                                        cx,
                                    );
                                }
                                Err(err) => {
                                    window.push_notification(
                                        Notification::error(err.to_string())
                                            .title("Delete failed"),
                                        cx,
                                    );
                                }
                            }
                        }
                        cx.notify();
                    });
                    true
                })
        });
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{} B", bytes)
    }
}

impl Render for BackupsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let compact = window.viewport_size().width < window.rem_size() * 70.0;
        let backup_dir_text = self
            .snapshot
            .as_ref()
            .map(|s| s.paths.backup_dir.display().to_string())
            .unwrap_or_else(|| "backup/".to_string());

        v_flex()
            .id("backups-scroll")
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
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xl().font_semibold().child("Data Snapshots & Backups"))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(format!(
                                        "WAL-safe SQLite VACUUM INTO + SHA-1 manifests in {}",
                                        backup_dir_text
                                    )),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            Button::new("backups-refresh")
                                .outline()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label("Refresh")
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reload_backup_list();
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .when_some(self.load_error.clone(), |el, err| {
                el.child(
                    Alert::warning(
                        "backups-load-err",
                        format!(
                            "Server directories were not found. Open Settings -> Data Paths to point IdolFestive to where your server files are stored.\n\nDetails: {}",
                            err
                        ),
                    )
                    .title("Server directories not configured"),
                )
            })
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .p_4()
                    .gap_3()
                    .items_center()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(div().flex_1().min_w_40().child(Input::new(&self.label_input).small()))
                    .child(
                        div().flex_shrink_0().child(
                            Button::new("create-backup-btn")
                                .primary()
                                .small()
                                .icon(IconName::Archive)
                                .label(if self.busy {
                                    "Working..."
                                } else {
                                    "Create snapshot"
                                })
                                .disabled(self.busy || self.snapshot.is_none())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_snapshot(window, cx);
                                })),
                        ),
                    ),
            )
            .child(if self.backups.is_empty() {
                div()
                    .p_6()
                    .child(
                        Empty::new().header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(Icon::new(IconName::Archive)),
                                )
                                .title(EmptyTitle::new().child("No snapshots yet"))
                                .description(EmptyDescription::new().child(
                                    "Create a snapshot above to capture consistent copies of userdata.db, serverstate.db, serverdata.db, and config.json.",
                                )),
                        ),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .gap_2()
                    .children(self.backups.iter().map(|b| {
                        let sid = b.snapshot_id.clone();
                        let sid_verify = sid.clone();
                        let sid_restore = sid.clone();
                        let sid_delete = sid.clone();
                        let file_summary = b
                            .files
                            .iter()
                            .map(|f| format!("{} ({})", f.name, format_bytes(f.size_bytes)))
                            .collect::<Vec<_>>()
                            .join(" | ");
                        let verify_tag = self.verifications.get(&sid).map(|v| {
                            if v.valid {
                                Pill::success().small().child("SHA-1 OK")
                            } else {
                                Pill::danger().small().child("Corrupted")
                            }
                        });

                        v_flex()
                            .id(ElementId::Name(SharedString::from(sid.clone())))
                            .min_w_0()
                            .p_4()
                            .gap_2()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .flex_wrap()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .truncate()
                                                    .child(sid.clone()),
                                            )
                                            .child(
                                                Pill::secondary().small().child(SharedString::from(
                                                    format!("region: {}", b.region_init_mode),
                                                )),
                                            )
                                            .child(
                                                Pill::secondary()
                                                    .small()
                                                    .child(SharedString::from(format_bytes(
                                                        b.total_bytes,
                                                    ))),
                                            )
                                            .when_some(verify_tag, |el, tag| el.child(tag)),
                                    )
                                    .child(if compact {
                                        let entity = cx.entity().downgrade();
                                        let busy = self.busy;
                                        Button::new(SharedString::from(format!(
                                            "backup-actions-{}",
                                            sid
                                        )))
                                        .outline()
                                        .small()
                                        .icon(IconName::Ellipsis)
                                        .label("Actions")
                                        .disabled(busy)
                                        .dropdown_menu_with_anchor(
                                            Anchor::TopRight,
                                            move |menu, _, _| {
                                                let e1 = entity.clone();
                                                let e2 = entity.clone();
                                                let e3 = entity.clone();
                                                let s1 = sid_verify.clone();
                                                let s2 = sid_restore.clone();
                                                let s3 = sid_delete.clone();
                                                menu.item(
                                                    PopupMenuItem::new("Verify SHA-1")
                                                        .icon(Icon::new(IconName::ShieldCheck))
                                                        .on_click(move |_, window, cx| {
                                                            let _ = e1.update(cx, |panel, cx| {
                                                                panel.verify_snapshot(
                                                                    s1.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                                .item(
                                                    PopupMenuItem::new("Restore snapshot")
                                                        .icon(Icon::new(IconName::ArchiveRestore))
                                                        .on_click(move |_, window, cx| {
                                                            let _ = e2.update(cx, |panel, cx| {
                                                                panel.confirm_restore(
                                                                    s2.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                                .separator()
                                                .item(
                                                    PopupMenuItem::new("Delete snapshot")
                                                        .icon(Icon::new(IconName::ArchiveX))
                                                        .on_click(move |_, window, cx| {
                                                            let _ = e3.update(cx, |panel, cx| {
                                                                panel.confirm_delete(
                                                                    s3.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                            },
                                        )
                                        .into_any_element()
                                    } else {
                                        h_flex()
                                            .gap_2()
                                            .flex_shrink_0()
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "verify-{}",
                                                    sid
                                                )))
                                                .outline()
                                                .small()
                                                .icon(IconName::ShieldCheck)
                                                .label("Verify")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.verify_snapshot(
                                                        sid_verify.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "restore-{}",
                                                    sid
                                                )))
                                                .outline()
                                                .small()
                                                .icon(IconName::ArchiveRestore)
                                                .label("Restore")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.confirm_restore(
                                                        sid_restore.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "delete-{}",
                                                    sid
                                                )))
                                                .danger()
                                                .small()
                                                .icon(IconName::ArchiveX)
                                                .accessibility_label("Delete snapshot")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.confirm_delete(
                                                        sid_delete.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                            )
                                            .into_any_element()
                                    }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "Created {} | {}",
                                        b.created_at_utc, file_summary
                                    )),
                            )
                    }))
                    .into_any_element()
            })
    }
}
