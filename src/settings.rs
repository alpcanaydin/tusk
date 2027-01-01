//! User preferences + the Settings window (⌘,).
//!
//! Prefs live in `~/Library/Application Support/ramen/settings.json` and in a
//! process-wide `RwLock`, so render code reads fonts with plain functions
//! ([`ui_font`], [`table_font`], …) without threading `cx` through.
//! Every change is saved immediately and applied live to all windows.

use std::sync::{LazyLock, RwLock};

use gpui_kit::assets::IconName;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::setting::{
    NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::component::{ActiveTheme as _, IndexPath, Root, Sizable as _, TitleBar};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::themes;
use crate::tr;

/// Which theme slot is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    /// Follow macOS light / dark.
    #[default]
    System,
    Light,
    Dark,
    /// Follow the Omarchy desktop's active theme (colors and light / dark).
    Omarchy,
}

impl Appearance {
    pub const ALL: [Appearance; 4] = [
        Appearance::System,
        Appearance::Light,
        Appearance::Dark,
        Appearance::Omarchy,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
            Appearance::Omarchy => crate::omarchy::NAME,
        }
    }

    fn from_label(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|a| a.label() == s)
            .unwrap_or_default()
    }

    /// Modes offered in the pickers: "Omarchy" only where Omarchy's theme
    /// exists (or it is the current choice).
    pub fn available() -> Vec<Appearance> {
        let current = get().appearance;
        Self::ALL
            .into_iter()
            .filter(|a| *a != Appearance::Omarchy || *a == current || crate::omarchy::detected())
            .collect()
    }

    /// Default mode: follow Omarchy's theme when it is there.
    fn initial() -> Self {
        if crate::omarchy::detected() {
            Appearance::Omarchy
        } else {
            Appearance::System
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub appearance: Appearance,
    /// Theme used in light mode / dark mode (chosen separately).
    pub light_theme: String,
    pub dark_theme: String,
    /// Pre-mode single `theme` from older settings files (migrated on load).
    #[serde(rename = "theme", skip_serializing)]
    legacy_theme: Option<String>,
    /// Interface font. Its size is the rem base, so it scales the whole UI
    /// .
    pub ui_font_family: String,
    pub ui_font_size: f32,
    /// Data grid, structure view and SQL editor ("buffer" font).
    pub table_font_family: String,
    pub table_font_size: f32,
    // ---- general ----
    /// Reconnect to the last connection when the app starts.
    pub reopen_last: bool,
    /// `statement_timeout` for new connections, seconds (0 = none).
    pub query_timeout_secs: u32,
    /// Linux renderer device ID (four hexadecimal digits); empty = automatic.
    pub gpu_device: String,
    /// Interface language: `system` | `en` | `zh-CN` (resolved in `i18n.rs`).
    pub language: String,
    // ---- SQL editor ----
    pub editor_line_numbers: bool,
    pub editor_soft_wrap: bool,
    pub editor_tab_size: u32,
    /// Keyword completions insert UPPERCASE.
    pub editor_uppercase_keywords: bool,
    // ---- data grid ----
    pub grid_stripes: bool,
    /// Keep each column's comment in the header, below its name.
    pub grid_show_column_comments: bool,
    pub null_text: String,
    /// Redis keys loaded per sidebar page (SCAN), more on "Load more".
    pub redis_keys_per_page: u32,
    // ---- safe mode ----
    /// Ask before DROP / TRUNCATE / ALTER and UPDATE / DELETE without WHERE.
    pub confirm_destructive: bool,
    /// Ask before ⌘S writes pending changes, and before the SQL editor runs
    /// a statement that writes (INSERT / UPDATE / DELETE / DDL).
    pub confirm_save: bool,
    /// Accent (primary) color name, see [`ACCENTS`]; "Theme" = the theme's own.
    pub accent: String,
    // ---- sidebar ----
    /// What the left sidebar lists: see [`SIDEBAR_LAYOUTS`].
    pub sidebar_layout: String,
    /// Connection groups folded in the "Connections tree" sidebar.
    pub sidebar_collapsed_groups: Vec<String>,
    // ---- filter bar defaults (its ☰ menu) ----
    /// Column picker order: "Table order" | "Alphabetical".
    pub filter_column_sort: String,
    /// New filter row's column: "First column" | "Primary key" | "Raw SQL".
    pub filter_default_column: String,
    /// New filter row's operator label (`=`, `Contains`, …).
    pub filter_default_operator: String,
    /// New filter rows start enabled.
    pub filter_default_enabled: bool,
    /// Grid order when no column is sorted: "Primary key ascending" |
    /// "Primary key descending" | "None".
    pub default_table_sort: String,
    // ---- AI panel ----
    /// The agent new chats start with (registry id or `custom:<name>`).
    pub agent: String,
    /// Agents added by hand: name → command, args, env.
    pub agent_servers: std::collections::BTreeMap<String, crate::acp_registry::CustomAgent>,
    /// Per agent, the session options picked last (model, mode, …), applied
    /// to new chats: agent id → option id → value.
    pub agent_config:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, serde_json::Value>>,
}

pub const FILTER_COLUMN_SORTS: [&str; 2] = ["Table order", "Alphabetical"];
pub const FILTER_DEFAULT_COLUMNS: [&str; 3] = ["First column", "Primary key", "Raw SQL"];
pub const TABLE_SORTS: [&str; 3] = ["Primary key ascending", "Primary key descending", "None"];
/// Sidebar layouts: the connected database's objects only, or every saved
/// connection (grouped) with the connected one's objects nested under it.
pub const SIDEBAR_LAYOUTS: [&str; 2] = ["Objects", "Connections tree"];

/// Accent choices (dark, light variant).
pub const ACCENTS: &[(&str, u32, u32)] = &[
    ("Teal", 0x2EB8A6, 0x0F8C7E),
    ("Blue", 0x4A90F0, 0x2F6FE0),
    ("Violet", 0x9B7CF4, 0x6D4FD8),
    // No orange / red / green: those mark edited / deleted / added rows.
    ("Magenta", 0xD66BD0, 0xA83AA0),
    ("Sky", 0x3FB6E8, 0x0B7CB0),
    ("Theme", 0, 0),
];

pub const UI_SIZE_RANGE: (f32, f32) = (10., 20.);
pub const TABLE_SIZE_RANGE: (f32, f32) = (9., 24.);

impl Default for Prefs {
    fn default() -> Self {
        Self {
            appearance: Appearance::initial(),
            light_theme: themes::DEFAULT_LIGHT.to_string(),
            dark_theme: themes::DEFAULT_DARK.to_string(),
            legacy_theme: None,
            ui_font_family: crate::theme::UI_FONT.to_string(),
            ui_font_size: 14.,
            table_font_family: crate::theme::MONO_FONT.to_string(),
            table_font_size: 13.,
            reopen_last: true,
            query_timeout_secs: 0,
            gpu_device: String::new(),
            language: crate::i18n::LANG_SYSTEM.to_string(),
            editor_line_numbers: true,
            editor_soft_wrap: false,
            editor_tab_size: 4,
            editor_uppercase_keywords: false,
            grid_stripes: true,
            grid_show_column_comments: false,
            null_text: "NULL".to_string(),
            redis_keys_per_page: 500,
            confirm_destructive: true,
            confirm_save: false,
            accent: "Teal".to_string(),
            sidebar_layout: SIDEBAR_LAYOUTS[0].into(),
            sidebar_collapsed_groups: Vec::new(),
            filter_column_sort: FILTER_COLUMN_SORTS[0].into(),
            filter_default_column: FILTER_DEFAULT_COLUMNS[0].into(),
            filter_default_operator: "=".into(),
            filter_default_enabled: true,
            default_table_sort: TABLE_SORTS[0].into(),
            agent: "claude-acp".into(),
            agent_servers: Default::default(),
            agent_config: Default::default(),
        }
    }
}

impl Prefs {
    fn sanitized(mut self) -> Self {
        self.light_theme = crate::legacy::theme(&self.light_theme);
        self.dark_theme = crate::legacy::theme(&self.dark_theme);
        let d = Prefs::default();
        if let Some(old) = self.legacy_theme.take() {
            let old = crate::legacy::theme(&old);
            if themes::names(true).contains(&old.as_str()) {
                self.light_theme = old;
            } else {
                self.dark_theme = old;
            }
        }
        if !themes::names(true).contains(&self.light_theme.as_str()) {
            self.light_theme = d.light_theme;
        }
        if !themes::names(false).contains(&self.dark_theme.as_str()) {
            self.dark_theme = d.dark_theme;
        }
        if self.ui_font_family.trim().is_empty() {
            self.ui_font_family = d.ui_font_family;
        }
        if self.table_font_family.trim().is_empty() {
            self.table_font_family = d.table_font_family;
        }
        self.ui_font_size = self
            .ui_font_size
            .round()
            .clamp(UI_SIZE_RANGE.0, UI_SIZE_RANGE.1);
        if !ACCENTS.iter().any(|(n, _, _)| *n == self.accent) {
            self.accent = d.accent.clone();
        }
        if !SIDEBAR_LAYOUTS.contains(&self.sidebar_layout.as_str()) {
            self.sidebar_layout = d.sidebar_layout.clone();
        }
        self.editor_tab_size = self.editor_tab_size.clamp(1, 8);
        self.query_timeout_secs = self.query_timeout_secs.min(86_400);
        self.redis_keys_per_page = self.redis_keys_per_page.clamp(50, 50_000);
        if self.gpu_device.len() != 4 || !self.gpu_device.bytes().all(|c| c.is_ascii_hexdigit()) {
            self.gpu_device.clear();
        }
        if !crate::i18n::LANGUAGES.contains(&self.language.as_str()) {
            self.language = d.language.clone();
        }
        if self.null_text.trim().is_empty() {
            self.null_text = d.null_text.clone();
        }
        self.table_font_size = self
            .table_font_size
            .round()
            .clamp(TABLE_SIZE_RANGE.0, TABLE_SIZE_RANGE.1);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{Prefs, SIDEBAR_LAYOUTS};

    #[test]
    fn gpu_preference_accepts_only_pci_device_ids() {
        let mut prefs = Prefs {
            gpu_device: "2520".into(),
            ..Prefs::default()
        };
        assert_eq!(prefs.clone().sanitized().gpu_device, "2520");
        prefs.gpu_device = "not-a-device".into();
        assert!(prefs.sanitized().gpu_device.is_empty());
    }

    #[test]
    fn language_defaults_to_system_and_rejects_unknown() {
        assert_eq!(
            Prefs::default().language,
            crate::i18n::LANG_SYSTEM.to_string()
        );
        let p: Prefs = serde_json::from_str(r#"{"language": "deutsch"}"#).unwrap();
        assert_eq!(p.sanitized().language, crate::i18n::LANG_SYSTEM);
        let p: Prefs = serde_json::from_str(r#"{"language": "zh-CN"}"#).unwrap();
        assert_eq!(p.sanitized().language, "zh-CN");
    }

    #[test]
    fn sidebar_layout_defaults_to_objects_and_rejects_unknown() {
        assert_eq!(Prefs::default().sidebar_layout, SIDEBAR_LAYOUTS[0]);
        let p: Prefs = serde_json::from_str(r#"{"sidebar_layout": "Sideways"}"#).unwrap();
        assert_eq!(p.sanitized().sidebar_layout, SIDEBAR_LAYOUTS[0]);
        let p: Prefs = serde_json::from_str(
            r#"{"sidebar_layout": "Connections tree", "sidebar_collapsed_groups": ["Acme"]}"#,
        )
        .unwrap();
        let p = p.sanitized();
        assert_eq!(p.sidebar_layout, SIDEBAR_LAYOUTS[1]);
        assert_eq!(p.sidebar_collapsed_groups, ["Acme"]);
    }

    /// Saved settings with numbers load back as the same numbers.
    #[test]
    fn saved_font_sizes_round_trip() {
        let p: Prefs =
            serde_json::from_str(r#"{"ui_font_size": 13.5, "table_font_size": 12}"#).unwrap();
        let back: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!((back.ui_font_size, back.table_font_size), (13.5, 12.0));
    }
}

// Behind an `Arc`: render code reads settings per cell, a whole-struct clone
// each time would copy every string and map.
static PREFS: LazyLock<RwLock<std::sync::Arc<Prefs>>> =
    LazyLock::new(|| RwLock::new(std::sync::Arc::new(load())));
/// The two font families as ready `SharedString`s (UI, table).
static FONTS: LazyLock<RwLock<(SharedString, SharedString)>> = LazyLock::new(|| {
    let p = get();
    RwLock::new((
        p.ui_font_family.clone().into(),
        p.table_font_family.clone().into(),
    ))
});

/// Read one field without cloning the struct.
fn with<R>(f: impl FnOnce(&Prefs) -> R) -> R {
    match PREFS.read() {
        Ok(p) => f(&p),
        Err(_) => f(&Prefs::default()),
    }
}

fn path() -> std::path::PathBuf {
    crate::db::connections_path().with_file_name("settings.json")
}

fn load() -> Prefs {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str::<Prefs>(&t).ok())
        .unwrap_or_default()
        .sanitized()
}

fn save(p: &Prefs) {
    let path = path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_string_pretty(p) {
        Ok(text) => {
            if let Err(e) = std::fs::write(&path, text) {
                log::warn!("settings save failed: {e}");
            }
        }
        Err(e) => log::warn!("settings serialize failed: {e}"),
    }
}

pub fn get() -> std::sync::Arc<Prefs> {
    PREFS.read().map(|p| p.clone()).unwrap_or_default()
}

#[cfg(target_os = "linux")]
pub fn apply_gpu_preference() {
    let device = &get().gpu_device;
    if !device.is_empty() {
        // Called before GPUI starts and before any threads can read the environment.
        unsafe { std::env::set_var("ZED_DEVICE_ID", device) };
    }
}

#[cfg(target_os = "linux")]
fn gpu_options() -> Vec<(SharedString, SharedString)> {
    let mut options = vec![("".into(), crate::tr!("settings.gpu.automatic").into())];
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return options;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("renderD") {
            continue;
        }
        let Ok(id) = std::fs::read_to_string(entry.path().join("device/device")) else {
            continue;
        };
        let id = id.trim().trim_start_matches("0x");
        if id.len() != 4 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let vendor =
            std::fs::read_to_string(entry.path().join("device/vendor")).unwrap_or_default();
        let vendor = match vendor.trim() {
            "0x8086" => "Intel",
            "0x10de" => "NVIDIA",
            "0x1002" => "AMD",
            _ => "GPU",
        };
        let id = id.to_ascii_lowercase();
        if options.iter().any(|(value, _)| value.as_ref() == id) {
            continue;
        }
        options.push((id.clone().into(), format!("{vendor} GPU (0x{id})").into()));
    }
    options[1..].sort_by(|a, b| a.1.cmp(&b.1));
    options
}

/// Change a setting: save, re-apply the theme and redraw every window.
pub fn update(cx: &mut App, f: impl FnOnce(&mut Prefs)) {
    let mut p = (*get()).clone();
    f(&mut p);
    let p = p.sanitized();
    if p == *get() {
        return;
    }
    save(&p);
    if let Ok(mut fonts) = FONTS.write() {
        *fonts = (
            p.ui_font_family.clone().into(),
            p.table_font_family.clone().into(),
        );
    }
    if let Ok(mut w) = PREFS.write() {
        *w = std::sync::Arc::new(p);
    }
    crate::theme::apply(cx);
    cx.refresh_windows();
}

/// Is the light theme in effect right now (setting + macOS appearance)?
pub fn is_light(cx: &App) -> bool {
    let system = || {
        matches!(
            cx.window_appearance(),
            WindowAppearance::Light | WindowAppearance::VibrantLight
        )
    };
    match get().appearance {
        Appearance::Light => true,
        Appearance::Dark => false,
        Appearance::System => system(),
        // Without a readable Omarchy theme, behave like "System".
        Appearance::Omarchy => crate::omarchy::palette().map_or_else(system, |p| p.light),
    }
}

/// The theme in effect right now.
pub fn active_theme(cx: &App) -> String {
    let p = get();
    if p.appearance == Appearance::Omarchy && crate::omarchy::palette().is_some() {
        crate::omarchy::NAME.to_string()
    } else if is_light(cx) {
        p.light_theme.clone()
    } else {
        p.dark_theme.clone()
    }
}

/// Pick a theme from the palette: it goes into its own mode's slot, and the
/// appearance switches to that mode if it isn't showing already — so the
/// choice is always visible.
pub fn choose_theme(cx: &mut App, name: &str) {
    let light = themes::names(true).contains(&name);
    let showing_light = is_light(cx);
    update(cx, |p| {
        if light {
            p.light_theme = name.to_string();
        } else {
            p.dark_theme = name.to_string();
        }
        if light != showing_light || p.appearance == Appearance::Omarchy {
            p.appearance = if light {
                Appearance::Light
            } else {
                Appearance::Dark
            };
        }
    });
}

pub fn ui_font() -> SharedString {
    FONTS.read().map(|f| f.0.clone()).unwrap_or_default()
}

/// Row text in the chrome (sidebar rows, tab labels).
pub fn ui_text() -> f32 {
    // Editor label scale: 0.875 of the UI size (14 → 12.25).
    with(|p| p.ui_font_size) * 0.875
}

/// Compact density: one formula for every list row
/// and bar outside the data grid, scaling with the UI font size.
/// At the default 13px row text: row 22, bar 26, tab strip 30.
pub fn row_h() -> f32 {
    // Heights keep the compact density they were tuned for.
    ((with(|p| p.ui_font_size) - 1.) * 1.7).round()
}

/// Toolbars / status bars / segmented controls around lists.
pub fn bar_h() -> f32 {
    row_h() + 4.
}

pub fn tab_h() -> f32 {
    row_h() + 8.
}

pub fn table_font() -> SharedString {
    FONTS.read().map(|f| f.1.clone()).unwrap_or_default()
}

pub fn table_text() -> f32 {
    with(|p| p.table_font_size)
}

/// The sidebar lists every saved connection (grouped), not just the
/// connected database's objects.
pub fn connections_tree() -> bool {
    with(|p| p.sidebar_layout == SIDEBAR_LAYOUTS[1])
}

/// Is this connection group folded in the connections-tree sidebar?
pub fn group_collapsed(name: &str) -> bool {
    with(|p| p.sidebar_collapsed_groups.iter().any(|g| g == name))
}

/// Fold / unfold a connection group in the connections-tree sidebar.
pub fn toggle_group_collapsed(cx: &mut App, name: &str) {
    update(cx, |p| {
        if let Some(i) = p.sidebar_collapsed_groups.iter().position(|g| g == name) {
            p.sidebar_collapsed_groups.remove(i);
        } else {
            p.sidebar_collapsed_groups.push(name.to_string());
        }
    });
}

// ---------------------------------------------------------------------------
// Settings window
// ---------------------------------------------------------------------------

#[derive(Default)]
struct OpenSettings(Option<AnyWindowHandle>);
impl Global for OpenSettings {}

type FontSelect = Entity<SelectState<SearchableVec<SharedString>>>;

pub struct SettingsWindow {
    focus: FocusHandle,
    /// Searchable pickers: a system has hundreds of families, too many for the
    /// kit's (non-virtualized) dropdown menu.
    ui_font: FontSelect,
    table_font: FontSelect,
    _subs: Vec<Subscription>,
}

impl SettingsWindow {
    /// Open (or focus) the settings window.
    pub fn open(cx: &mut App) {
        if let Some(handle) = cx.default_global::<OpenSettings>().0
            && cx
                .update_window(handle, |_, window, _| window.activate_window())
                .is_ok()
        {
            return;
        }
        let bounds = Bounds::centered(None, size(px(860.), px(600.)), cx);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(560.), px(360.))),
                focus: !crate::background(),
                kind: crate::theme::secondary_window_kind(),
                ..TitleBar::window_options()
            },
            |window, cx| {
                let view = cx.new(|cx| SettingsWindow::new(window, cx));
                view.read(cx).focus.clone().focus(window, cx);
                cx.new(|cx| Root::new(view, window, cx))
            },
        );
        match result {
            Ok(handle) => cx.set_global(OpenSettings(Some(handle.into()))),
            Err(e) => log::warn!("settings window failed to open: {e}"),
        }
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fonts = font_options(cx);
        let p = get();
        let mut picker = |current: &str, set: fn(&mut Prefs, String)| {
            let ix = fonts.iter().position(|f| f.as_ref() == current);
            let state = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(fonts.clone()),
                    ix.map(IndexPath::new),
                    window,
                    cx,
                )
                .searchable(true)
            });
            let sub = cx.subscribe(
                &state,
                move |_, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                    let SelectEvent::Confirm(Some(v)) = ev else {
                        return;
                    };
                    let v = v.to_string();
                    update(cx, |p| set(p, v));
                },
            );
            (state, sub)
        };
        let (ui_font, s1) = picker(&p.ui_font_family, |p, v| p.ui_font_family = v);
        let (table_font, s2) = picker(&p.table_font_family, |p, v| p.table_font_family = v);
        Self {
            focus: cx.focus_handle(),
            ui_font,
            table_font,
            _subs: vec![s1, s2],
        }
    }

    /// A font picker row: the Select plus a reset to the default family.
    fn font_field(state: &FontSelect, is_ui: bool) -> SettingField<SharedString> {
        let family = move || {
            let p = get();
            if is_ui {
                p.ui_font_family.clone()
            } else {
                p.table_font_family.clone()
            }
        };
        let default = if is_ui {
            Prefs::default().ui_font_family
        } else {
            Prefs::default().table_font_family
        };
        let render_state = state.clone();
        let reset_state = state.clone();
        let dirty_default = default.clone();
        SettingField::render(move |_, _, _| Select::new(&render_state).small().w(px(220.)))
            .on_reset(
                move |_| family() != dirty_default,
                move |window, cx| {
                    let v = default.clone();
                    update(cx, |p| {
                        if is_ui {
                            p.ui_font_family = v.clone();
                        } else {
                            p.table_font_family = v.clone();
                        }
                    });
                    reset_state.update(cx, |s, cx| {
                        s.set_selected_value(&SharedString::from(v), window, cx)
                    });
                },
            )
    }

    fn pages(&self) -> Vec<SettingPage> {
        let d = Prefs::default();
        // Theme names are brand / data identifiers: shown raw, like the palette.
        let options = |light: bool| -> Vec<(SharedString, SharedString)> {
            themes::names(light)
                .into_iter()
                .map(|n| (SharedString::from(n), SharedString::from(n)))
                .collect()
        };
        // The dropdown separates storage from display: the value (first slot)
        // is what `Appearance::from_label` matches, so it stays English; only
        // the label is translated.
        let mode_label = |a: Appearance| -> SharedString {
            match a {
                Appearance::System => tr!("settings.appearance.system").into(),
                Appearance::Light => tr!("settings.appearance.light").into(),
                Appearance::Dark => tr!("settings.appearance.dark").into(),
                // A desktop brand name.
                Appearance::Omarchy => a.label().into(),
            }
        };
        let modes: Vec<(SharedString, SharedString)> = Appearance::available()
            .into_iter()
            .map(|a| (SharedString::from(a.label()), mode_label(a)))
            .collect();
        let size_opts = |(min, max): (f32, f32)| NumberFieldOptions {
            min: min as f64,
            max: max as f64,
            step: 1.,
        };

        // One group per page, so the sidebar lists pages only (a page with
        // several titled groups also lists them as scroll-to entries, which
        // looked broken on pages too short to scroll).
        let appearance = SettingPage::new(tr!("settings.page.appearance"))
            .icon(IconName::Palette)
            .group(
                SettingGroup::new()
                    .title(tr!("settings.group.theme"))
                    .item(
                        SettingItem::new(
                            tr!("settings.mode.title"),
                            SettingField::dropdown(
                                modes,
                                |_| get().appearance.label().into(),
                                |v: SharedString, cx| {
                                    update(cx, |p| p.appearance = Appearance::from_label(&v))
                                },
                            )
                            .default_value(SharedString::from(d.appearance.label())),
                        )
                        .description(tr!("settings.mode.description")),
                    )
                    .item(
                        SettingItem::new(
                            tr!("settings.accent.title"),
                            SettingField::dropdown(
                                ACCENTS
                                    .iter()
                                    .map(|(n, _, _)| {
                                        let label: SharedString = match *n {
                                            "Teal" => tr!("settings.accent.teal").into(),
                                            "Blue" => tr!("settings.accent.blue").into(),
                                            "Violet" => tr!("settings.accent.violet").into(),
                                            "Magenta" => tr!("settings.accent.magenta").into(),
                                            "Sky" => tr!("settings.accent.sky").into(),
                                            _ => tr!("settings.accent.theme").into(),
                                        };
                                        (SharedString::from(*n), label)
                                    })
                                    .collect(),
                                |_| get().accent.clone().into(),
                                |v: SharedString, cx| update(cx, |p| p.accent = v.to_string()),
                            )
                            .default_value(SharedString::from(d.accent.clone())),
                        )
                        .description(tr!("settings.accent.description")),
                    )
                    .item(
                        SettingItem::new(
                            tr!("settings.light_theme.title"),
                            SettingField::scrollable_dropdown(
                                options(true),
                                |_| get().light_theme.clone().into(),
                                |v: SharedString, cx| update(cx, |p| p.light_theme = v.to_string()),
                            )
                            .default_value(SharedString::from(d.light_theme.clone())),
                        )
                        .description(tr!("settings.light_theme.description")),
                    )
                    .item(
                        SettingItem::new(
                            tr!("settings.dark_theme.title"),
                            SettingField::scrollable_dropdown(
                                options(false),
                                |_| get().dark_theme.clone().into(),
                                |v: SharedString, cx| update(cx, |p| p.dark_theme = v.to_string()),
                            )
                            .default_value(SharedString::from(d.dark_theme.clone())),
                        )
                        .description(tr!("settings.dark_theme.description")),
                    ),
            );
        let interface = SettingPage::new(tr!("settings.page.interface"))
            .icon(IconName::PanelLeft)
            .group(
                SettingGroup::new()
                    .title(tr!("settings.group.ui_font"))
                    .item(
                        SettingItem::new(
                            tr!("settings.font_family.title"),
                            Self::font_field(&self.ui_font, true),
                        )
                        .description(tr!("settings.font_family.ui_description")),
                    )
                    .item(
                        SettingItem::new(
                            tr!("settings.font_size.title"),
                            SettingField::number_input(
                                size_opts(UI_SIZE_RANGE),
                                |_| get().ui_font_size as f64,
                                |v, cx| update(cx, |p| p.ui_font_size = v as f32),
                            )
                            .default_value(d.ui_font_size as f64),
                        )
                        .description(tr!("settings.font_size.ui_description")),
                    ),
            )
            .group(
                SettingGroup::new()
                    .title(tr!("settings.group.layout"))
                    .item(
                        SettingItem::new(
                            tr!("settings.sidebar_layout.title"),
                            SettingField::dropdown(
                                SIDEBAR_LAYOUTS
                                    .iter()
                                    .map(|n| {
                                        let label: SharedString = match *n {
                                            "Objects" => {
                                                tr!("settings.sidebar_layout.objects").into()
                                            }
                                            _ => tr!("settings.sidebar_layout.connections_tree")
                                                .into(),
                                        };
                                        (SharedString::from(*n), label)
                                    })
                                    .collect(),
                                |_| get().sidebar_layout.clone().into(),
                                |v: SharedString, cx| {
                                    update(cx, |p| p.sidebar_layout = v.to_string())
                                },
                            )
                            .default_value(SharedString::from(d.sidebar_layout.clone())),
                        )
                        .description(tr!("settings.sidebar_layout.description")),
                    ),
            );
        let data = SettingPage::new(tr!("settings.page.data_grid"))
            .icon(IconName::Table2)
            .group(
                SettingGroup::new()
                    .title(tr!("settings.group.table_font"))
                    .item(
                        SettingItem::new(
                            tr!("settings.font_family.title"),
                            Self::font_field(&self.table_font, false),
                        )
                        .description(tr!("settings.font_family.data_description")),
                    )
                    .item(
                        SettingItem::new(
                            tr!("settings.font_size.title"),
                            SettingField::number_input(
                                size_opts(TABLE_SIZE_RANGE),
                                |_| get().table_font_size as f64,
                                |v, cx| update(cx, |p| p.table_font_size = v as f32),
                            )
                            .default_value(d.table_font_size as f64),
                        )
                        .description(tr!("settings.font_size.data_description")),
                    ),
            );
        let switch = |title: String,
                      desc: String,
                      get_v: fn(&Prefs) -> bool,
                      set_v: fn(&mut Prefs, bool),
                      default: bool| {
            SettingItem::new(
                title,
                SettingField::switch(
                    move |_| get_v(&get()),
                    move |v, cx| update(cx, |p| set_v(p, v)),
                )
                .default_value(default),
            )
            .description(desc)
        };
        let general_group = SettingGroup::new()
            .title(tr!("settings.group.startup"))
            .item(
                SettingItem::new(
                    tr!("settings.language.title"),
                    SettingField::dropdown(
                        vec![
                            (
                                SharedString::from(crate::i18n::LANG_SYSTEM),
                                tr!("settings.language.system").into(),
                            ),
                            // Language names shown in their own script (autonyms).
                            (SharedString::from(crate::i18n::LANG_EN), "English".into()),
                            (
                                SharedString::from(crate::i18n::LANG_ZH_CN),
                                "简体中文".into(),
                            ),
                        ],
                        |_| get().language.clone().into(),
                        |v: SharedString, cx| crate::i18n::set_language(cx, &v),
                    )
                    .default_value(SharedString::from(d.language.clone())),
                )
                .description(tr!("settings.language.description")),
            )
            .item(switch(
                tr!("settings.reopen_last.title"),
                tr!("settings.reopen_last.description"),
                |p| p.reopen_last,
                |p, v| p.reopen_last = v,
                d.reopen_last,
            ))
            .item(
                SettingItem::new(
                    tr!("settings.query_timeout.title"),
                    SettingField::number_input(
                        NumberFieldOptions {
                            min: 0.,
                            max: 86_400.,
                            step: 30.,
                        },
                        |_| get().query_timeout_secs as f64,
                        |v, cx| update(cx, |p| p.query_timeout_secs = v as u32),
                    )
                    .default_value(d.query_timeout_secs as f64),
                )
                .description(tr!("settings.query_timeout.description")),
            );
        #[cfg(target_os = "linux")]
        let general_group = general_group.item(
            SettingItem::new(
                tr!("settings.gpu_device.title"),
                SettingField::dropdown(
                    gpu_options(),
                    |_| get().gpu_device.clone().into(),
                    |v: SharedString, cx| update(cx, |p| p.gpu_device = v.to_string()),
                )
                .default_value(SharedString::default()),
            )
            .description(tr!("settings.gpu_device.description")),
        );
        let general = SettingPage::new(tr!("settings.page.general"))
            .icon(IconName::Settings2)
            .group(general_group);
        let editor = SettingPage::new(tr!("settings.page.sql_editor"))
            .icon(IconName::SquareTerminal)
            .group(
                SettingGroup::new()
                    .title(tr!("settings.group.editor"))
                    .item(switch(
                        tr!("settings.line_numbers.title"),
                        tr!("settings.line_numbers.description"),
                        |p| p.editor_line_numbers,
                        |p, v| p.editor_line_numbers = v,
                        d.editor_line_numbers,
                    ))
                    .item(switch(
                        tr!("settings.soft_wrap.title"),
                        tr!("settings.soft_wrap.description"),
                        |p| p.editor_soft_wrap,
                        |p, v| p.editor_soft_wrap = v,
                        d.editor_soft_wrap,
                    ))
                    .item(
                        SettingItem::new(
                            tr!("settings.tab_size.title"),
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 1.,
                                    max: 8.,
                                    step: 1.,
                                },
                                |_| get().editor_tab_size as f64,
                                |v, cx| update(cx, |p| p.editor_tab_size = v as u32),
                            )
                            .default_value(d.editor_tab_size as f64),
                        )
                        .description(tr!("settings.tab_size.description")),
                    )
                    .item(switch(
                        tr!("settings.uppercase_keywords.title"),
                        tr!("settings.uppercase_keywords.description"),
                        |p| p.editor_uppercase_keywords,
                        |p, v| p.editor_uppercase_keywords = v,
                        d.editor_uppercase_keywords,
                    )),
            );
        let data = data.group(
            SettingGroup::new()
                .title(tr!("settings.group.display"))
                .item(switch(
                    tr!("settings.stripes.title"),
                    tr!("settings.stripes.description"),
                    |p| p.grid_stripes,
                    |p, v| p.grid_stripes = v,
                    d.grid_stripes,
                ))
                .item(switch(
                    tr!("settings.column_comments.title"),
                    tr!("settings.column_comments.description"),
                    |p| p.grid_show_column_comments,
                    |p, v| p.grid_show_column_comments = v,
                    d.grid_show_column_comments,
                ))
                .item(
                    SettingItem::new(
                        tr!("settings.null_display.title"),
                        SettingField::input(
                            |_| get().null_text.clone().into(),
                            |v: SharedString, cx| update(cx, |p| p.null_text = v.to_string()),
                        )
                        .default_value(SharedString::from(d.null_text.clone())),
                    )
                    .description(tr!("settings.null_display.description")),
                )
                .item(
                    SettingItem::new(
                        tr!("settings.redis_page.title"),
                        SettingField::number_input(
                            NumberFieldOptions {
                                min: 50.,
                                max: 50_000.,
                                step: 100.,
                            },
                            |_| get().redis_keys_per_page as f64,
                            |v, cx| update(cx, |p| p.redis_keys_per_page = v as u32),
                        )
                        .default_value(d.redis_keys_per_page as f64),
                    )
                    .description(tr!("settings.redis_page.description")),
                ),
        );
        let safety = SettingPage::new(tr!("settings.page.safe_mode"))
            .icon(IconName::ShieldCheck)
            .group(
                SettingGroup::new()
                    .title(tr!("settings.group.confirmations"))
                    .item(switch(
                        tr!("settings.confirm_destructive.title"),
                        tr!("settings.confirm_destructive.description"),
                        |p| p.confirm_destructive,
                        |p, v| p.confirm_destructive = v,
                        d.confirm_destructive,
                    ))
                    .item(switch(
                        tr!("settings.confirm_save.title"),
                        tr!("settings.confirm_save.description"),
                        |p| p.confirm_save,
                        |p, v| p.confirm_save = v,
                        d.confirm_save,
                    )),
            );
        vec![general, appearance, interface, editor, data, safety]
    }
}

/// Installed font families for the pickers (Pravka, the embedded default,
/// first). Hidden system families (`.SF…`) are skipped.
fn font_options(cx: &App) -> Vec<SharedString> {
    let mut names: Vec<String> = cx
        .text_system()
        .all_font_names()
        .into_iter()
        .filter(|n| !n.starts_with('.') && !n.is_empty())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    let default = crate::theme::UI_FONT.to_string();
    names.retain(|n| *n != default);
    std::iter::once(default)
        .chain(names)
        .map(SharedString::from)
        .collect()
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .track_focus(&self.focus)
            .key_context(crate::dialog_keys::CONTEXT)
            .on_action(crate::dialog_keys::close)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.background)
            .text_color(t.foreground)
            .font_family(ui_font())
            .child(
                TitleBar::new()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .justify_center()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr!("settings.window.title")),
                    )
                    .child(div().w(px(60.))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Settings::new("ramen-settings").small().pages(self.pages())),
            )
    }
}
