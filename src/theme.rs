//! Ramen theme: config birebir.
//!
//! Kaynak: `~/.config/zed/settings.json` + `~/.config/zed/themes/_default.json`
//! içindeki "Le Blackque orange" (dark, system modunda aktif tema).
//!
//! - UI font: Pravka 14, buffer/mono font: Pravka 13, weight 400
//!
//! - Arka plan #000000, border #222222, accent #4a90f0 (UI mavisi; tablo ikonuyla ayni)
//! - Syntax renkleri asagida birebir tema dosyasindan.
//!
//! Fontlar `assets/fonts/` altina gomulu (include_bytes ile yuklenir).

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;

use crate::tr;

/// "Le Blackque orange" paleti — birebir hex degerler.
/// Referans palet: fazlasi Phase 6/7'de (syntax highlight) kullanilacak.
#[allow(dead_code)]
pub mod palette {
    pub const BACKGROUND: u32 = 0x000000;
    pub const TAB_BAR: u32 = 0x00000A;
    pub const TOOLBAR: u32 = 0x00000A;
    pub const ELEVATED: u32 = 0x111111;
    pub const BORDER: u32 = 0x222222;
    // Primary text brighter than secondary, so the hierarchy reads (the
    // terminal foreground #BFBFBF sat below the old #C8C8C8 hint).
    pub const FOREGROUND: u32 = 0xE0E0E0;
    pub const HINT: u32 = 0x8E8E93; // secondary text (macOS secondaryLabel)
    // UI accent: the table-icon blue (user choice 2026-09-23, was the old
    // orange #FF9040). Syntax `type` stays orange — it comes from the theme.
    pub const ACCENT: u32 = 0x4A90F0; // scrollbar thumb, caret, primary
    pub const ACCENT_DIM: u32 = 0x4A90F0; // alpha varyantlari temada islenir

    // Syntax (Le Blackque orange `syntax` tablosundan birebir)
    pub const SYNTAX_KEYWORD: u32 = 0x01B0FF;
    pub const SYNTAX_STRING: u32 = 0xABE682;
    pub const SYNTAX_NUMBER: u32 = 0xD77757;
    pub const SYNTAX_COMMENT: u32 = 0x637777;
    pub const SYNTAX_FUNCTION: u32 = 0x05DCDC;
    pub const SYNTAX_TYPE: u32 = 0xFF9040;
    pub const SYNTAX_BOOLEAN: u32 = 0xFF7878;
    pub const SYNTAX_OPERATOR: u32 = 0xFF7878;
    pub const SYNTAX_VARIABLE: u32 = 0xFFDC96;
    pub const SYNTAX_CONSTANT: u32 = 0x82AAFF;
    pub const SYNTAX_PUNCT_BRACKET: u32 = 0x169FFF;

    // Status / diagnostic
    pub const RED: u32 = 0xE50000; // bright red
    pub const GREEN: u32 = 0x00D900; // bright green
    pub const YELLOW: u32 = 0xE5E500; // bright yellow
    pub const BLUE: u32 = 0x0000FF; // bright blue

    // theme_overrides (settings.json) — search vurgusu
    pub const SEARCH_MATCH: u32 = 0xFF6A00;
    pub const SEARCH_ACTIVE_MATCH: u32 = 0xFFA500;
}

/// Pending-change tints: edited rows orange, rows /
/// objects marked for deletion red, newly added rows green. Unsaved until ⌘S.
pub const EDITED: u32 = 0xFF9040;
pub const DELETED: u32 = 0xE5484D;
pub const ADDED: u32 = 0x3FB950;

/// Default fonts. The live values come from
/// the user's settings: `settings::ui_font()` / `ui_text()` (sidebar rows,
/// tabs — one step below the UI size) and `settings::table_font()` /
/// `table_text()` (grid, structure, SQL editor). `text_xs` / `text_sm` are
/// rem-based, and the kit Root sets rem = the UI font size.
pub const UI_FONT: &str = "Pravka";
pub const MONO_FONT: &str = "Pravka";

/// Gomulu Pravka fontlarini text system'e yukler.
/// TTF'ler `assets/fonts/` altinda repoya gomulu.
pub fn load_embedded_fonts(cx: &mut App) -> anyhow::Result<()> {
    use std::borrow::Cow;
    let regular: Cow<'static, [u8]> =
        Cow::Borrowed(include_bytes!("../assets/fonts/Pravka-Regular.ttf").as_slice());
    let bold: Cow<'static, [u8]> =
        Cow::Borrowed(include_bytes!("../assets/fonts/Pravka-Bold.ttf").as_slice());
    let italic: Cow<'static, [u8]> =
        Cow::Borrowed(include_bytes!("../assets/fonts/Pravka-Italic.ttf").as_slice());
    let bold_italic: Cow<'static, [u8]> =
        Cow::Borrowed(include_bytes!("../assets/fonts/Pravka-BoldItalic.ttf").as_slice());
    let semibold: Cow<'static, [u8]> =
        Cow::Borrowed(include_bytes!("../assets/fonts/Pravka-Semibold.ttf").as_slice());
    cx.text_system()
        .add_fonts(vec![regular, bold, italic, bold_italic, semibold])?;
    Ok(())
}

/// Applies the theme + fonts from the user's settings (`settings.rs`).
/// Called at startup and whenever a setting changes.
///
/// "Ramen Dark" is the kit default dark theme plus the Le Blackque overrides
/// ([`apply_ramen_dark`]); every other theme is a kit `ThemeConfig` built from
/// a palette in `themes.rs`, so the kit derives the remaining shades.
pub fn apply(cx: &mut App) {
    use gpui_kit::component::theme::{ThemeConfig, ThemeRegistry};
    use std::rc::Rc;

    let prefs = crate::settings::get();
    let light = crate::settings::is_light(cx);
    let name = crate::settings::active_theme(cx);
    // Light mode always has a palette (Ramen Light is the default one).
    let pal = crate::themes::find(&name)
        .or_else(|| {
            (name == crate::omarchy::NAME)
                .then(crate::omarchy::palette)
                .flatten()
        })
        .or_else(|| {
            light
                .then(|| crate::themes::find(crate::themes::DEFAULT_LIGHT))
                .flatten()
        });
    let config: Rc<ThemeConfig> =
        match pal.map(|p| serde_json::from_value::<ThemeConfig>(crate::themes::config_json(p))) {
            Some(Ok(c)) => Rc::new(c),
            Some(Err(e)) => {
                log::warn!("theme {name} failed to parse: {e}");
                ThemeRegistry::global(cx).default_dark_theme().clone()
            }
            None => ThemeRegistry::global(cx).default_dark_theme().clone(),
        };
    let mode = if pal.is_some_and(|p| p.light) {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    if !cx.has_global::<Theme>() {
        Theme::change(ThemeMode::Dark, None, cx);
    }
    {
        let theme = Theme::global_mut(cx);
        if mode.is_dark() {
            theme.dark_theme = config;
        } else {
            theme.light_theme = config;
        }
    }
    Theme::change(mode, None, cx);
    {
        let theme = Theme::global_mut(cx);
        match pal {
            None => apply_ramen_dark(theme),
            // Colors Ramen Dark sets by hand would otherwise survive a
            // switch to another theme: take them from this palette.
            Some(p) => {
                let c = |v: u32| -> Hsla { rgb(v).into() };
                theme.colors.tab_bar = c(p.surface);
                theme.colors.tab = c(p.surface);
                theme.colors.tab_active = c(p.bg);
                theme.colors.group_box = c(p.surface);
                theme.colors.input = c(crate::themes::visible_input(p));
                theme.colors.red = c(p.red);
                theme.colors.green = c(p.green);
                theme.colors.yellow = c(p.yellow);
                theme.colors.blue = c(p.blue);
                // Some themes use one color for borders and raised surfaces
                // (popovers, sheets): lift the border so it shows on both.
                let border = crate::themes::visible_border(p);
                theme.colors.border = c(border);
                let (rule, alpha) = crate::themes::grid_rule_rgba(p);
                theme.colors.table_row_border = c(rule).opacity(alpha);
            }
        }
        theme.font_family = prefs.ui_font_family.clone().into();
        theme.font_size = px(prefs.ui_font_size);
        theme.mono_font_family = prefs.table_font_family.clone().into();
        theme.mono_font_size = px(prefs.table_font_size);
        theme.radius = px(6.);
        theme.radius_lg = px(6.);
        // Sidebars (Settings) share the window background.
        let bg = theme.colors.background;
        theme.colors.sidebar = bg;
        theme.tokens.sidebar = bg.into();
        theme.tokens.background = bg.into();
        // Toasts bottom-right, clear of the status bar.
        theme.notification.placement = gpui_kit::Anchor::BottomRight;
        theme.notification.margins.bottom = px(40.);
        theme.notification.margins.right = px(12.);
        // Settings ▸ Appearance ▸ Accent Color. Omarchy themes bring their
        // own accent, which matches the rest of the desktop.
        if let Some(&(_, dark_c, light_c)) = crate::settings::ACCENTS
            .iter()
            .find(|(n, _, _)| *n == prefs.accent && *n != "Theme")
            .filter(|_| name != crate::omarchy::NAME)
        {
            let c: Hsla = rgb(if light { light_c } else { dark_c }).into();
            let colors = &mut theme.colors;
            colors.accent = c;
            colors.primary = c;
            colors.primary_hover = c.opacity(0.9);
            colors.primary_active = c.opacity(0.8);
            colors.caret = c;
            colors.ring = c;
            colors.link = c;
            colors.scrollbar_thumb = c;
            colors.list_active_border = c;
            colors.table_active_border = c;
            colors.drag_border = c.opacity(0.65);
            colors.drop_target = c.opacity(0.2);
        }
        // Selected grid row: the accent, unless it reads like a pending
        // change color (edited / deleted / added) — then plain blue.
        let accent = theme.colors.accent;
        let sel = if crate::themes::clashes_with_changes(accent) {
            Hsla::from(rgb(if light { 0x2F6FE0 } else { 0x4A90F0 }))
        } else {
            accent
        };
        theme.tokens.table_active = sel.opacity(if light { 0.16 } else { 0.24 }).into();
        // The selected cell's frame.
        theme.colors.table_active_border = sel;
    }
    Theme::sync_base(cx);
}

/// The default theme: the user's "Le Blackque orange", on top of the kit
/// default dark colors.
fn apply_ramen_dark(theme: &mut Theme) {
    {
        // Syntax + editor colors straight from the user's theme file
        // (`~/.config/zed/themes/_default.json` → "Le Blackque orange" with the
        // settings.json overrides). The kit's HighlightTheme uses the same
        // schema as themes, so it deserializes 1:1.
        match serde_json::from_str::<gpui_kit::component::highlighter::HighlightTheme>(
            include_str!("../assets/zed-theme.json"),
        ) {
            Ok(h) => theme.highlight_theme = std::sync::Arc::new(h),
            Err(e) => log::warn!("zed theme parse failed: {e}"),
        }

        theme.colors.background = rgb(palette::BACKGROUND).into();
        theme.colors.foreground = rgb(palette::FOREGROUND).into();
        theme.colors.accent = rgb(palette::ACCENT).into();
        theme.colors.accent_foreground = rgb(0xFFFFFF).into();
        theme.colors.border = rgb(palette::BORDER).into();
        theme.colors.primary = rgb(palette::ACCENT).into();
        theme.colors.primary_foreground = rgb(palette::BACKGROUND).into();
        theme.colors.title_bar = rgb(palette::BACKGROUND).into();
        theme.colors.title_bar_border = rgb(palette::BORDER).into();
        theme.colors.status_bar = rgb(palette::BACKGROUND).into();
        theme.colors.status_bar_border = rgb(palette::BORDER).into();
        theme.colors.muted = rgb(palette::ELEVATED).into();
        theme.colors.muted_foreground = rgb(palette::HINT).into();
        theme.colors.caret = rgb(palette::ACCENT).into();
        // Focus ring: blue (settings screenshots), independent of accent.
        theme.colors.ring = rgb(0x2F81F7).into();
        theme.colors.link = rgb(palette::SYNTAX_KEYWORD).into();
        theme.colors.scrollbar_thumb = rgb(palette::ACCENT).into();
        // Controls sit lighter than the page:
        // inputs AND default buttons derive from this token.
        // The kit draws input edges in this color and fills at 30% of it:
        // #2A edge, ~#1A fill on the #12 cards.
        theme.colors.input = rgb(0x2A2A2A).into();
        theme.colors.popover = rgb(palette::ELEVATED).into();
        theme.colors.popover_foreground = rgb(palette::FOREGROUND).into();
        // Syntax eslemesi: diagnostic/status renkleri ANSI bright karsiliklari
        theme.colors.red = rgb(palette::RED).into();
        // Softer than the terminal green for success states.
        theme.colors.green = rgb(0x4CC38A).into();
        // "modified" yellow (tab labels, warnings); ANSI #E5E500 is too acid.
        theme.colors.yellow = rgb(0xE8C84A).into();
        // Terminal bright blue (#0000FF) is unreadable on black as text; the kit
        // uses `blue` for completion-match highlights, so use UI blue.
        theme.colors.blue = rgb(0x5B9BFF).into();
    }
    theme.colors.tab_bar = rgb(palette::TAB_BAR).into();
    theme.colors.tab = rgb(0x141414).into();
    theme.colors.group_box = rgb(0x121212).into();
    // Grid: plain rows are the page (= sidebar) color, stripes a faint lift,
    // the active row a neutral gray of this theme.
    theme.tokens.table = Hsla::from(rgb(palette::BACKGROUND)).into();
    theme.tokens.table_even = Hsla::from(rgb(0x0C0C0C)).into();
    // Rules as translucent white: #1D on black, still a lighter line over
    // tinted (selected / pending) rows.
    theme.colors.table_row_border = Hsla::from(rgb(0xFFFFFF)).opacity(0.11);
}

/// Secondary text (captions, hints, metadata): 0.8125 rem — 11.4 px at the
/// default 14 px UI size. The kit's `text_xs` (0.75 rem, 10.5 px) reads too
/// small in the thin UI font.
pub trait TextCaption: Styled + Sized {
    fn text_caption(self) -> Self {
        self.text_size(rems(0.8125))
    }
}

impl<T: Styled> TextCaption for T {}

/// Corner radii: controls and chips, cards and rows, sheets and panels.
pub const RADIUS_SM: Pixels = px(4.);
pub const RADIUS_MD: Pixels = px(6.);
pub const RADIUS_LG: Pixels = px(10.);

/// The scrim behind in-window sheets. A black tint does nothing on the black
/// dark themes, so dark mode fades what's behind toward the page color.
pub fn backdrop(t: &gpui_kit::component::theme::Theme) -> Hsla {
    if t.is_dark() {
        t.background.opacity(0.85)
    } else {
        gpui_kit::black().opacity(0.2)
    }
}

/// A destructive context-menu item: red label, listed last.
pub fn danger_item(
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui_kit::component::menu::PopupMenuItem {
    use gpui_kit::component::theme::ActiveTheme as _;
    let label: SharedString = label.into();
    gpui_kit::component::menu::PopupMenuItem::element(move |_, cx| {
        div().text_color(cx.theme().red).child(label.clone())
    })
    .on_click(on_click)
}

/// The selected row of a list (sidebar objects, connections, pickers).
pub fn selection(t: &gpui_kit::component::theme::Theme) -> Hsla {
    t.accent.opacity(0.18)
}

/// A table's "nothing here" state: one muted line, centered. Every grid-like
/// view says what is missing ("No indexes", "No triggers"…) the same way.
pub fn empty_state(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    use gpui_kit::component::theme::ActiveTheme as _;
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .text_sm()
                .font_family(crate::settings::ui_font())
                .child(text.into()),
        )
        .into_any_element()
}

/// The button that reveals a written file in the platform's file manager.
/// A `&'static str` const would freeze the language of the first render:
/// this reads the locale every time, like `danger_item_owned` does for menus.
pub fn reveal_label() -> String {
    if cfg!(target_os = "macos") {
        tr!("theme.reveal_macos")
    } else if cfg!(windows) {
        tr!("theme.reveal_windows")
    } else {
        tr!("theme.reveal_linux")
    }
}

/// Font features for literal text such as CLI flags: the UI font's
/// ligatures would draw `--format` as `—format`.
pub fn no_ligatures() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![
        ("calt".into(), 0),
        ("liga".into(), 0),
        ("dlig".into(), 0),
    ]))
}

/// Secondary windows (connection dialog, settings, export, backup, about).
/// On Linux they're parented to the main window, so tiling compositors
/// (Hyprland, Sway…) float them instead of tiling them beside it.
pub fn secondary_window_kind() -> gpui_kit::WindowKind {
    if cfg!(target_os = "linux") {
        gpui_kit::WindowKind::Floating
    } else {
        gpui_kit::WindowKind::Normal
    }
}
