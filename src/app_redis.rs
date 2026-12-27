//! Redis in the workspace (child module of `app`): the key tree folded on
//! `:`, loaded a page at a time (Load more / Load all / search the server),
//! a key tab's TTL button and the keys' Expire In menu, and the New Key
//! popover on the sidebar's "+".

use std::time::{Duration, SystemTime};

use gpui_kit::component::Selectable as _;
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;

use super::*;

/// The New Key popover's fields.
pub(super) struct NewKey {
    name: Entity<InputState>,
    ttl: Entity<InputState>,
    ty: &'static str,
    _subs: Vec<Subscription>,
}

/// The open TTL popover: which key, and its seconds field.
pub(super) struct TtlEdit {
    key: (String, String),
    input: Entity<InputState>,
    _sub: Subscription,
}

const TYPES: [&str; 6] = ["string", "hash", "list", "set", "zset", "stream"];
const EXPIRE_PRESETS: [(&str, i64); 4] = [
    ("1 Minute", 60),
    ("1 Hour", 3_600),
    ("1 Day", 86_400),
    ("1 Week", 604_800),
];
/// "Load all" asks first past this many keys left to load.
const LOAD_ALL_ASK: i64 = 10_000;

/// Sidebar filter text → SCAN glob: `api` → `*api*`, glob characters
/// matched literally.
fn search_glob(text: &str) -> String {
    let mut g = String::from("*");
    for c in text.chars() {
        if "*?[]\\".contains(c) {
            g.push('\\');
        }
        g.push(c);
    }
    g.push('*');
    g
}

/// Seconds left as `12s`, `59m 12s`, `3h 5m`, `2d 3h`.
fn fmt_ttl(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86_400, secs / 3_600 % 24, secs / 60 % 60, secs % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{s}s"),
        (0, 0, _) => format!("{m}m {s}s"),
        (0, _, _) => format!("{h}h {m}m"),
        _ => format!("{d}d {h}h"),
    }
}

/// A new key's first item by type (Redis keeps no empty keys), as grid
/// insert columns; the driver picks the type from the column names.
fn first_item(ty: &str) -> &'static [(&'static str, &'static str)] {
    match ty {
        "hash" => &[("field", "New field"), ("value", "New value")],
        "list" => &[("index", "0"), ("value", "New item")],
        "set" => &[("member", "New member")],
        "zset" => &[("member", "New member"), ("score", "0")],
        "stream" => &[("fields", r#"{"field":"value"}"#)],
        _ => &[("value", "")],
    }
}

fn with_app(cx: &mut App, f: impl FnOnce(&mut RamenApp, &mut Context<RamenApp>)) {
    let view = cx.global::<RamenHandle>().0.clone();
    view.update(cx, f);
}

impl RamenApp {
    pub(super) fn is_redis(&self) -> bool {
        db::engine() == crate::engine::Engine::Redis
    }

    // ---------- key tree ----------

    /// Redis keys folded on `:` like a path (`api_cache:sidebar:1` →
    /// api_cache ▸ sidebar ▸ the key): folders first with their key
    /// counts, then the keys of that level. A filter opens every folder.
    pub(super) fn redis_tree(
        &self,
        prefix: &str,
        keys: &[&String],
        depth: usize,
        open_all: bool,
        out: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let mut folders: std::collections::BTreeMap<&str, Vec<&String>> = Default::default();
        let mut leaves = Vec::new();
        for &k in keys {
            match k[prefix.len()..].split_once(':') {
                Some((seg, _)) => folders.entry(seg).or_default().push(k),
                None => leaves.push(k),
            }
        }
        let indent = px(depth as f32 * 12.);
        for (seg, members) in folders {
            let path = format!("{prefix}{seg}:");
            let open = open_all || self.redis_open.contains(&path);
            out.push(
                div()
                    .pl(indent)
                    .child(self.redis_folder_row(&path, seg, members.len(), open, cx))
                    .into_any_element(),
            );
            if open {
                self.redis_tree(&path, &members, depth + 1, open_all, out, cx);
            }
        }
        for k in leaves {
            out.push(
                div()
                    .pl(indent)
                    .child(self.object_row(TableKind::Table, k, cx))
                    .into_any_element(),
            );
        }
    }

    /// A key folder line: chevron · folder · name · key count.
    fn redis_folder_row(
        &self,
        path: &str,
        name: &str,
        count: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = cx.theme();
        let (muted, fg) = (t.muted_foreground, t.foreground);
        let (toggle, prefix) = (path.to_string(), path.to_string());
        div()
            .id(SharedString::from(format!("redis-folder-{path}")))
            .flex()
            .items_center()
            .gap_1p5()
            .px_2()
            .h(px(crate::settings::row_h()))
            .rounded(crate::theme::RADIUS_SM)
            .hover(|this| this.bg(muted.opacity(0.08)))
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(11.))
                .text_color(muted),
            )
            .child(
                Icon::new(if open {
                    IconName::FolderOpen
                } else {
                    IconName::Folder
                })
                .size(px(13.))
                .text_color(muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(crate::settings::ui_text()))
                    .font_family(crate::settings::ui_font())
                    .text_color(fg)
                    .child(if name.is_empty() { "(empty)" } else { name }.to_string()),
            )
            .child(
                div()
                    .flex_none()
                    .text_caption()
                    .text_color(muted)
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.redis_open.remove(&toggle) {
                    this.redis_open.insert(toggle.clone());
                }
                cx.notify();
            }))
            .context_menu(move |menu: PopupMenu, _, _| {
                let p = prefix.clone();
                menu.item(
                    PopupMenuItem::new("New Key Here…").on_click(move |_, window, cx| {
                        let p = p.clone();
                        with_app(cx, |app, cx| app.open_new_key(p, window, cx));
                    }),
                )
            })
            .into_any_element()
    }

    /// A Redis key's type as a small colored tag (`HASH`, `LIST`, …).
    pub(super) fn key_type_badge(ty: &str) -> AnyElement {
        let color = match ty {
            "string" => 0x4FA3E0,
            "hash" => 0xB07CE8,
            "list" => 0x3FB950,
            "set" => 0xE8A33D,
            "zset" => 0xE5484D,
            "stream" => 0xD4C24A,
            _ => 0x8B8B8B,
        };
        div()
            .flex_none()
            .px_1()
            .rounded(crate::theme::RADIUS_SM)
            .bg(rgb(color).opacity(0.15))
            .text_caption()
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(color))
            .child(ty.to_uppercase())
            .into_any_element()
    }

    /// `KEYS (500 / 12,345)` while more are left to load.
    pub(super) fn redis_count_label(&self, shown: usize) -> String {
        match (&self.objects.cursor, self.objects.total) {
            (Some(_), Some(total)) => format!("{shown} / {}", super::fmt_int(total)),
            _ => shown.to_string(),
        }
    }

    /// Rows under the key tree: search the server for the filter, back to
    /// all keys after a search, Load more / Load all.
    pub(super) fn redis_list_footer(
        &self,
        filter: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let accent = cx.theme().accent;
        let link = |id: &'static str, icon: IconName, label: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .h(px(crate::settings::row_h()))
                .rounded(crate::theme::RADIUS_SM)
                .text_size(px(crate::settings::ui_text()))
                .font_family(crate::settings::ui_font())
                .text_color(accent)
                .hover(|this| this.bg(muted.opacity(0.08)))
                .child(Icon::new(icon).size(px(12.)))
                .child(div().min_w_0().truncate().child(label))
        };
        let mut rows = Vec::new();
        if self.redis_busy {
            rows.push(
                div()
                    .px_2()
                    .py_1()
                    .text_caption()
                    .text_color(muted)
                    .child("Loading keys…")
                    .into_any_element(),
            );
            return rows;
        }
        let filter = filter.trim();
        let glob = search_glob(filter);
        // The loaded keys are all of them for this filter when nothing is
        // left to scan and the list isn't another search's result.
        let partial = self.objects.cursor.is_some() || !self.redis_pattern.is_empty();
        if !filter.is_empty() && partial && self.redis_pattern != glob {
            rows.push(
                link(
                    "redis-search",
                    IconName::Search,
                    format!("Search all keys for “{filter}”"),
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.redis_scan(Some(glob.clone()), false, cx)
                    }),
                )
                .into_any_element(),
            );
        }
        if filter.is_empty() && !self.redis_pattern.is_empty() {
            rows.push(
                link("redis-all", IconName::Undo2, "Show all keys".into())
                    .on_click(
                        cx.listener(|this, _, _, cx| {
                            this.redis_scan(Some(String::new()), false, cx)
                        }),
                    )
                    .into_any_element(),
            );
        }
        if self.objects.cursor.is_some() {
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .child(
                        link("redis-more", IconName::ChevronDown, "Load more".into()).on_click(
                            cx.listener(|this, _, _, cx| this.redis_scan(None, false, cx)),
                        ),
                    )
                    .child(
                        link("redis-load-all", IconName::ChevronsDown, "Load all".into()).on_click(
                            cx.listener(|this, _, window, cx| this.redis_load_all(window, cx)),
                        ),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    /// Scan keys into the sidebar: the next page of the current list
    /// (`pattern` None), or a fresh list for `pattern` ("" = every key);
    /// `all` reads on to the end.
    pub(super) fn redis_scan(
        &mut self,
        pattern: Option<String>,
        all: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(pool) = self.pool.clone() else {
            return;
        };
        if self.redis_busy {
            return;
        }
        let fresh = pattern.is_some();
        let pattern = pattern.unwrap_or_else(|| self.redis_pattern.clone());
        let cursor = match (&self.objects.cursor, fresh) {
            (_, true) => "0".to_string(),
            (Some(c), false) => c.clone(),
            (None, false) => return,
        };
        let schema = self.current_schema.clone();
        self.redis_busy = true;
        cx.notify();
        cx.spawn(async move |weak, cx: &mut AsyncApp| {
            let result = pool
                .driver()
                .scan_keys(schema.clone(), cursor, pattern.clone(), all)
                .await;
            let _ = weak.update(cx, |this: &mut RamenApp, cx| {
                this.redis_busy = false;
                if this.current_schema != schema {
                    return;
                }
                match result {
                    Ok(page) => {
                        let o = &mut this.objects;
                        if fresh {
                            this.redis_pattern = pattern;
                            o.tables.clear();
                            o.tags.clear();
                        }
                        o.tables.extend(page.tables);
                        o.tables.sort();
                        o.tables.dedup();
                        o.tags.extend(page.tags);
                        o.cursor = page.cursor;
                        o.total = page.total.or(o.total);
                        this.refresh_quick_open_tables();
                    }
                    Err(e) => this.toast(false, format!("Loading keys failed: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Load all": asks first when many keys are left.
    fn redis_load_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let left = self.objects.total.unwrap_or(0) - self.objects.tables.len() as i64;
        if left <= LOAD_ALL_ASK {
            self.redis_scan(None, true, cx);
            return;
        }
        let answer = crate::dialog_keys::confirm(
            window,
            PromptLevel::Warning,
            &format!("Load {} more keys?", super::fmt_int(left)),
            Some(
                "Every key is read from the server and listed; this can be slow on a remote database.",
            ),
            "Load All",
            cx,
        );
        cx.spawn(async move |weak, cx: &mut AsyncApp| {
            if answer.await {
                let _ = weak.update(cx, |this: &mut RamenApp, cx| {
                    this.redis_scan(None, true, cx)
                });
            }
        })
        .detach();
    }

    // ---------- TTL ----------

    /// Read a key's TTL into `key_expiry` (for its tab's TTL button).
    pub(super) fn fetch_key_ttl(&mut self, schema: String, key: String, cx: &mut Context<Self>) {
        let Some(pool) = self.pool.clone() else {
            return;
        };
        cx.spawn(async move |weak, cx: &mut AsyncApp| {
            let result = pool.driver().key_ttl(schema.clone(), key.clone()).await;
            let _ = weak.update(cx, |this: &mut RamenApp, cx| {
                match result {
                    Ok(-2) | Err(_) => this.key_expiry.remove(&(schema, key)),
                    Ok(t) if t < 0 => this.key_expiry.insert((schema, key), None),
                    Ok(t) => this.key_expiry.insert(
                        (schema, key),
                        Some(SystemTime::now() + Duration::from_secs(t as u64)),
                    ),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Expire a key in `ttl` seconds (None: never), then re-read it.
    pub(super) fn set_key_ttl(
        &mut self,
        schema: String,
        key: String,
        ttl: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let Some(pool) = self.pool.clone() else {
            return;
        };
        cx.spawn(async move |weak, cx: &mut AsyncApp| {
            let result = pool
                .driver()
                .set_key_ttl(schema.clone(), key.clone(), ttl)
                .await;
            let _ = weak.update(cx, |this: &mut RamenApp, cx| {
                match result {
                    Ok(()) => this.toast(
                        true,
                        match ttl {
                            Some(t) => format!("{key} expires in {}", fmt_ttl(t as u64)),
                            None => format!("{key} never expires"),
                        },
                    ),
                    Err(e) => this.toast(false, format!("TTL failed: {e}")),
                }
                this.fetch_key_ttl(schema, key, cx);
            });
        })
        .detach();
    }

    /// TTL popover field text → seconds (empty / -1: never expires).
    fn apply_ttl_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.ttl_edit.take() else {
            return;
        };
        let text = edit.input.read(cx).value().trim().to_string();
        let ttl = match text.as_str() {
            "" | "-1" => None,
            t => match t.parse::<i64>() {
                Ok(n) if n > 0 => Some(n),
                _ => {
                    self.toast(
                        false,
                        "TTL is a number of seconds above 0 (empty: never expires).",
                    );
                    cx.notify();
                    return;
                }
            },
        };
        let (schema, key) = edit.key;
        self.set_key_ttl(schema, key, ttl, cx);
        cx.notify();
    }

    /// The key tab's TTL button (bottom bar): time left or "No expiry";
    /// click edits it in seconds, as ARDM's TTL box does.
    pub(super) fn ttl_button(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(tab) = self.grid_tab(ix) else {
            return div().into_any_element();
        };
        let key = (tab.table.schema.clone(), tab.table.name.clone());
        let label = match self.key_expiry.get(&key) {
            None => "TTL …".to_string(),
            Some(None) => "No expiry".to_string(),
            Some(Some(at)) => match at.duration_since(SystemTime::now()) {
                Ok(left) => format!("TTL {}", fmt_ttl(left.as_secs())),
                Err(_) => "Expired".to_string(),
            },
        };
        let edit = self
            .ttl_edit
            .as_ref()
            .filter(|e| e.key == key)
            .map(|e| e.input.clone());
        let muted = cx.theme().muted_foreground;
        let open_key = key.clone();
        let mut popover = Popover::new(("redis-ttl", ix))
            .anchor(gpui_kit::Anchor::BottomLeft)
            .open(edit.is_some())
            .on_open_change(move |open, window, cx| {
                let k = open_key.clone();
                with_app(cx, |app, cx| {
                    if *open {
                        app.open_ttl_edit(k, window, cx);
                    } else {
                        app.ttl_edit = None;
                        cx.notify();
                    }
                });
            })
            .trigger(
                Button::new(("redis-ttl-btn", ix))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Clock).size(px(12.)))
                    .label(label)
                    .tooltip("Time to live"),
            );
        if let Some(input) = edit {
            popover = popover
                .track_focus(&input.read(cx).focus_handle(cx))
                .content(move |_, _, _| {
                    let set = Button::new("ttl-set")
                        .label("Set")
                        .small()
                        .primary()
                        .on_click(|_, _, cx| with_app(cx, |app, cx| app.apply_ttl_edit(cx)));
                    let never = Button::new("ttl-never")
                        .label("No Expiry")
                        .small()
                        .on_click(|_, _, cx| {
                            with_app(cx, |app, cx| {
                                if let Some(e) = app.ttl_edit.take() {
                                    app.set_key_ttl(e.key.0, e.key.1, None, cx);
                                }
                                cx.notify();
                            })
                        });
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_1()
                        .w(px(220.))
                        .child(
                            Input::new(&input)
                                .small()
                                .suffix(div().text_caption().text_color(muted).child("seconds")),
                        )
                        .child(div().flex().gap_2().child(set).child(never))
                        .child(div().text_caption().text_color(muted).child(
                            crate::kbd::rich_colored("[enter] sets · empty: no expiry", muted),
                        ))
                });
        }
        popover.into_any_element()
    }

    fn open_ttl_edit(
        &mut self,
        key: (String, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let secs = match self.key_expiry.get(&key) {
            Some(Some(at)) => at
                .duration_since(SystemTime::now())
                .map(|d| d.as_secs().to_string())
                .unwrap_or_default(),
            _ => String::new(),
        };
        let input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("No expiry");
            st.set_value(secs, window, cx);
            st
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.apply_ttl_edit(cx);
            }
        });
        self.ttl_edit = Some(TtlEdit {
            key: key.clone(),
            input,
            _sub: sub,
        });
        // Fresh time left while the field is open.
        self.fetch_key_ttl(key.0, key.1, cx);
        cx.notify();
    }

    /// A key's "Expire In ▸" submenu: presets and No Expiry.
    pub(super) fn expire_menu(
        name: String,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> Entity<PopupMenu> {
        PopupMenu::build(window, cx, move |mut m, _, _| {
            let presets = EXPIRE_PRESETS.iter().map(|&(l, s)| (l, Some(s)));
            for (i, (label, ttl)) in presets.chain([("No Expiry", None)]).enumerate() {
                if i == EXPIRE_PRESETS.len() {
                    m = m.separator();
                }
                let n = name.clone();
                m = m.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    let n = n.clone();
                    with_app(cx, |app, cx| {
                        let schema = app.current_schema.clone();
                        app.set_key_ttl(schema, n, ttl, cx);
                    });
                }));
            }
            m
        })
    }

    // ---------- New Key ----------

    /// The sidebar's "+" on Redis: a popover with the key's name, type
    /// and TTL.
    pub(super) fn new_key_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let form = self
            .new_key
            .as_ref()
            .map(|f| (f.name.clone(), f.ttl.clone(), f.ty));
        let mut popover = Popover::new("redis-new-key")
            .anchor(gpui_kit::Anchor::TopRight)
            .open(form.is_some())
            .on_open_change(|open, window, cx| {
                let open = *open;
                with_app(cx, |app, cx| {
                    if open {
                        app.open_new_key(String::new(), window, cx);
                    } else {
                        app.new_key = None;
                        cx.notify();
                    }
                });
            })
            .trigger(
                Button::new("sidebar-new")
                    .ghost()
                    .xsmall()
                    .child(Icon::new(IconName::Plus).size(px(13.)).text_color(muted))
                    .tooltip("New Key"),
            );
        if let Some((name, ttl, ty)) = form {
            popover =
                popover
                    .track_focus(&name.read(cx).focus_handle(cx))
                    .content(move |_, _, cx| {
                        let fg = cx.theme().foreground;
                        let label = |s: &'static str| {
                            div()
                                .w(px(40.))
                                .flex_none()
                                .text_sm()
                                .text_color(fg)
                                .child(s)
                        };
                        let types = div().flex().flex_wrap().gap_1().children(TYPES.map(|t| {
                            Button::new(SharedString::from(format!("new-key-{t}")))
                                .xsmall()
                                .outline()
                                .selected(t == ty)
                                .label(t)
                                .on_click(move |_, _, cx| {
                                    with_app(cx, |app, cx| {
                                        if let Some(f) = &mut app.new_key {
                                            f.ty = t;
                                        }
                                        cx.notify();
                                    })
                                })
                        }));
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_1()
                            .w(px(300.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(label("Key"))
                                    .child(div().flex_1().child(Input::new(&name).small())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_2()
                                    .child(label("Type"))
                                    .child(types),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(label("TTL"))
                                    .child(div().flex_1().child(Input::new(&ttl).small().suffix(
                                        div().text_caption().text_color(muted).child("seconds"),
                                    ))),
                            )
                            .child(
                                Button::new("new-key-create")
                                    .label("Create")
                                    .small()
                                    .primary()
                                    .w_full()
                                    .on_click(|_, window, cx| {
                                        with_app(cx, |app, cx| app.create_key(window, cx))
                                    }),
                            )
                            .child(div().text_caption().text_color(muted).child(
                                "Created with one placeholder item; edit it in the key's tab.",
                            ))
                    });
        }
        popover.into_any_element()
    }

    /// Open the New Key popover, the name prefilled with `prefix` (a
    /// folder's `api_cache:sidebar:`).
    pub(super) fn open_new_key(
        &mut self,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("user:1");
            st.set_value(prefix, window, cx);
            st
        });
        let ttl = cx.new(|cx| InputState::new(window, cx).placeholder("No expiry"));
        let subs = [&name, &ttl]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        this.create_key(window, cx);
                    }
                })
            })
            .collect();
        self.new_key = Some(NewKey {
            name,
            ttl,
            ty: "string",
            _subs: subs,
        });
        cx.notify();
    }

    /// Create the New Key popover's key (refusing an existing name), set
    /// its TTL, list it and open its tab.
    fn create_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(pool), Some(form)) = (self.pool.clone(), self.new_key.as_ref()) else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_string();
        let ttl_text = form.ttl.read(cx).value().trim().to_string();
        let ty = form.ty;
        if name.is_empty() {
            self.toast(false, "Name the key first.");
            cx.notify();
            return;
        }
        let ttl = match ttl_text.parse::<i64>() {
            _ if ttl_text.is_empty() => None,
            Ok(n) if n > 0 => Some(n),
            _ => {
                self.toast(
                    false,
                    "TTL is a number of seconds above 0 (empty: never expires).",
                );
                cx.notify();
                return;
            }
        };
        let schema = self.current_schema.clone();
        let item = first_item(ty);
        let cols: Vec<String> = item.iter().map(|(c, _)| db::quote_ident(c)).collect();
        let stmt = Stmt {
            sql: format!(
                "INSERT INTO {}.{} ({}) VALUES ({})",
                db::quote_ident(&schema),
                db::quote_ident(&name),
                cols.join(", "),
                vec!["?"; cols.len()].join(", ")
            ),
            params: item.iter().map(|(_, v)| Some(v.to_string())).collect(),
        };
        cx.spawn_in(window, async move |weak, cx| {
            let d = pool.driver();
            let result = async {
                if d.key_ttl(schema.clone(), name.clone()).await? != -2 {
                    return Err(format!("“{name}” already exists."));
                }
                d.batch(vec![stmt]).await?;
                if ttl.is_some() {
                    d.set_key_ttl(schema.clone(), name.clone(), ttl).await?;
                }
                Ok(())
            }
            .await;
            let _ = weak.update_in(cx, |this: &mut RamenApp, window, cx| {
                match result {
                    Ok(()) => {
                        this.new_key = None;
                        if this.current_schema == schema {
                            let o = &mut this.objects;
                            if let Err(at) = o.tables.binary_search(&name) {
                                o.tables.insert(at, name.clone());
                            }
                            o.tags.insert(name.clone(), ty.to_string());
                            o.total = o.total.map(|n| n + 1);
                            // Unfold its folders so the new key shows.
                            for (i, _) in name.match_indices(':') {
                                this.redis_open.insert(name[..=i].to_string());
                            }
                            this.refresh_quick_open_tables();
                        }
                        this.toast(true, format!("Created {name}"));
                        this.on_pick_object(TableKind::Table, name, window, cx);
                    }
                    Err(e) => this.toast(false, format!("New key failed: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn globs_and_ttl_text() {
        assert_eq!(super::search_glob("api"), "*api*");
        assert_eq!(super::search_glob("a*[b]"), r"*a\*\[b\]*");
        assert_eq!(super::fmt_ttl(12), "12s");
        assert_eq!(super::fmt_ttl(3_552), "59m 12s");
        assert_eq!(super::fmt_ttl(90_000), "1d 1h");
    }
}
