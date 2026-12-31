use crate::pill::Pill;
use crate::app_state::{LoadStatus, RuntimeSnapshot};
use idolfestive_core::{
    HttpLogSnapshot, HttpRequestRecord, read_jsonl_records, read_local_ipc_token,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::Button,
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement as _,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;

pub struct HttpTrafficPanel {
    workspace_root: PathBuf,
    server_address: String,
    records: Vec<HttpRequestRecord>,
    total_recorded: u64,
    source_label: String,
    last_error: Option<String>,
    loading: bool,
    search_input: Entity<InputState>,
    query: String,
    poll_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl HttpTrafficPanel {
    pub fn new(workspace_root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter by client IP, path, host, origin, or user-agent")
        });
        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_ascii_lowercase();
                cx.notify();
            }
        });

        let mut panel = Self {
            workspace_root,
            server_address: "127.0.0.1:8080".to_string(),
            records: Vec::new(),
            total_recorded: 0,
            source_label: "Not refreshed yet".to_string(),
            last_error: None,
            loading: false,
            search_input,
            query: String::new(),
            poll_task: None,
            _subscriptions: vec![sub],
        };
        panel.refresh(window, cx);
        panel
    }

    pub fn set_status(&mut self, status: &LoadStatus, window: &mut Window, cx: &mut Context<Self>) {
        if let LoadStatus::Loaded(snap) = status {
            let snap: &RuntimeSnapshot = snap.as_ref();
            self.workspace_root = snap.paths.workspace_root.clone();
            self.server_address = normalize_local_endpoint(&snap.config.server_address);
            self.refresh(window, cx);
        }
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.last_error = None;
        let endpoint = self.server_address.clone();
        let workspace_root = self.workspace_root.clone();
        let jsonl_path = workspace_root.join("runtime_http_log.jsonl");

        self.poll_task = Some(cx.spawn_in(window, async move |this, cx| {
            let fetched = cx
                .background_spawn(async move {
                    let ipc_token = read_local_ipc_token(&workspace_root);
                    fetch_http_log(&endpoint, &jsonl_path, ipc_token.as_deref())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match fetched {
                    Ok((snap, source)) => {
                        this.records = snap.records;
                        this.total_recorded = snap.total_recorded;
                        this.source_label = source;
                        this.last_error = None;
                    }
                    Err(err) => {
                        this.last_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn clear_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let endpoint = self.server_address.clone();
        let workspace_root = self.workspace_root.clone();
        let jsonl_path = workspace_root.join("runtime_http_log.jsonl");
        self.poll_task = Some(cx.spawn_in(window, async move |this, cx| {
            let _ = cx
                .background_spawn(async move {
                    let ipc_token = read_local_ipc_token(&workspace_root);
                    let _ = local_http_request(
                        &endpoint,
                        "POST",
                        "/api/http-log/clear",
                        ipc_token.as_deref(),
                    );
                    if jsonl_path.exists() {
                        let _ = std::fs::write(&jsonl_path, "");
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.records.clear();
                this.total_recorded = 0;
                window.push_notification(Notification::info("HTTP request log cleared"), cx);
                cx.notify();
            });
        }));
    }

    fn status_tag(status: u16) -> Tag {
        let label = SharedString::from(status.to_string());
        if status >= 500 {
            Pill::danger().small().child(label)
        } else if status >= 400 {
            Pill::warning().small().child(label)
        } else if status >= 300 {
            Pill::secondary().small().child(label)
        } else {
            Pill::success().small().child(label)
        }
    }
}

fn normalize_local_endpoint(addr: &str) -> String {
    if let Some(port) = addr.strip_prefix("0.0.0.0:") {
        format!("127.0.0.1:{}", port)
    } else if let Some(port) = addr.strip_prefix("[::]:") {
        format!("127.0.0.1:{}", port)
    } else {
        addr.to_string()
    }
}

fn local_http_request(
    endpoint: &str,
    method: &str,
    path: &str,
    ipc_token: Option<&str>,
) -> Option<String> {
    use std::io::{Read as _, Write as _};
    use std::net::{TcpStream, ToSocketAddrs as _};
    use std::time::Duration;

    let addr = endpoint.to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    let token_header = ipc_token
        .map(|t| format!("X-IdolFestive-Local-Token: {}\r\n", t))
        .unwrap_or_default();
    let req = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\n{}Connection: close\r\nContent-Length: 0\r\n\r\n",
        method, path, endpoint, token_header
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let (headers, body) = text.split_once("\r\n\r\n")?;
    if !headers.starts_with("HTTP/1.1 200") && !headers.starts_with("HTTP/1.0 200") {
        return None;
    }
    Some(body.to_string())
}

fn fetch_http_log(
    endpoint: &str,
    jsonl_path: &PathBuf,
    ipc_token: Option<&str>,
) -> anyhow::Result<(HttpLogSnapshot, String)> {
    if let Some(body) = local_http_request(
        endpoint,
        "GET",
        "/api/http-log?limit=200&quiet=1",
        ipc_token,
    )
        && let Ok(snap) = serde_json::from_str::<HttpLogSnapshot>(&body)
    {
        return Ok((snap, format!("Live server ({})", endpoint)));
    }

    let mut records = read_jsonl_records(jsonl_path, 200)?;
    records.reverse();
    let total = records.len() as u64;
    Ok((
        HttpLogSnapshot {
            total_recorded: total,
            buffered: records.len(),
            records,
        },
        format!("Local log file ({})", jsonl_path.display()),
    ))
}

impl Render for HttpTrafficPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let compact = window.viewport_size().width < window.rem_size() * 66.0;
        let q = &self.query;

        let filtered: Vec<&HttpRequestRecord> = self
            .records
            .iter()
            .filter(|r| {
                if q.is_empty() {
                    return true;
                }
                r.effective_client_ip.to_ascii_lowercase().contains(q)
                    || r.remote_addr.to_ascii_lowercase().contains(q)
                    || r.path.to_ascii_lowercase().contains(q)
                    || r.method.to_ascii_lowercase().contains(q)
                    || r.forwarded_for
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(q)
                    || r.host
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(q)
                    || r.origin
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(q)
                    || r.user_agent
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(q)
            })
            .collect();

        v_flex()
            .id("traffic-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_6()
            .gap_5()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xl().font_semibold().child("HTTP Traffic & Origins"))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(format!(
                                        "Source: {} | {} buffered ({} recorded)",
                                        self.source_label,
                                        self.records.len(),
                                        self.total_recorded
                                    )),
                            ),
                    )
                    .child(if compact {
                        let entity = cx.entity().downgrade();
                        Button::new("traffic-actions-dropdown")
                            .outline()
                            .small()
                            .icon(IconName::Ellipsis)
                            .label("Actions")
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                let e1 = entity.clone();
                                let e2 = entity.clone();
                                menu.item(
                                    PopupMenuItem::new("Refresh log")
                                        .icon(Icon::new(IconName::RefreshCw))
                                        .on_click(move |_, window, cx| {
                                            let _ = e1.update(cx, |panel, cx| {
                                                panel.refresh(window, cx);
                                            });
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("Clear log")
                                        .icon(Icon::new(IconName::ArchiveX))
                                        .on_click(move |_, window, cx| {
                                            let _ = e2.update(cx, |panel, cx| {
                                                panel.clear_log(window, cx);
                                            });
                                        }),
                                )
                            })
                            .into_any_element()
                    } else {
                        h_flex()
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                Button::new("traffic-refresh")
                                    .outline()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .label("Refresh")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.refresh(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("traffic-clear")
                                    .outline()
                                    .small()
                                    .label("Clear log")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.clear_log(window, cx);
                                    })),
                            )
                            .into_any_element()
                    }),
            )
            .when_some(self.last_error.clone(), |el, err| {
                el.child(Alert::error("traffic-error", err).title("Could not read HTTP log"))
            })
            .child(
                div().w_full().max_w_96().child(
                    Input::new(&self.search_input)
                        .small()
                        .prefix(Icon::new(IconName::Search))
                        .cleanable(true),
                ),
            )
            .child(if filtered.is_empty() {
                div()
                    .p_6()
                    .child(
                        Empty::new().header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(Icon::new(IconName::Globe)),
                                )
                                .title(EmptyTitle::new().child("No HTTP requests recorded"))
                                .description(EmptyDescription::new().child(
                                    "Start idolfestive from Overview and send requests to inspect client IP, proxy headers, Host, Origin, and latency.",
                                )),
                        ),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .children(filtered.into_iter().take(120).map(|rec| {
                        let proxy_detail = match (&rec.forwarded_for, &rec.real_ip) {
                            (Some(xff), _) => format!("X-Forwarded-For: {}", xff),
                            (None, Some(rip)) => format!("X-Real-IP: {}", rip),
                            (None, None) => format!("Direct peer: {}", rec.remote_addr),
                        };
                        let origin_detail = format!(
                            "Host: {} | Origin: {} | UA: {}",
                            rec.host.as_deref().unwrap_or("-"),
                            rec.origin
                                .as_deref()
                                .or(rec.referer.as_deref())
                                .unwrap_or("-"),
                            rec.user_agent.as_deref().unwrap_or("-")
                        );
                        let full_path = match &rec.query {
                            Some(qs) => format!("{}?{}", rec.path, qs),
                            None => rec.path.clone(),
                        };
                        let timing_text = format!(
                            "{:.2} ms | {}",
                            rec.latency_ms, rec.timestamp_utc
                        );

                        v_flex()
                            .id(("http-req-row", rec.id as usize))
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
                                    .gap_3()
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_2()
                                            .items_center()
                                            .child(div().flex_shrink_0().child(Self::status_tag(rec.status)))
                                            .child(
                                                div().flex_shrink_0().child(
                                                    Pill::secondary()
                                                        .small()
                                                        .child(SharedString::from(rec.method.clone())),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_medium()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .truncate()
                                                    .child(full_path),
                                            ),
                                    )
                                    .when(!compact, |el| {
                                        el.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .font_family(theme.mono_font_family.clone())
                                                .text_color(theme.muted_foreground)
                                                .child(timing_text.clone()),
                                        )
                                    }),
                            )
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        div().flex_shrink_0().child(
                                            Pill::primary().small().child(SharedString::from(format!(
                                                "From {}",
                                                rec.effective_client_ip
                                            ))),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(proxy_detail),
                                    ),
                            )
                            .when(compact, |el| {
                                el.child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(timing_text),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(origin_detail),
                            )
                    }))
                    .into_any_element()
            })
    }
}
