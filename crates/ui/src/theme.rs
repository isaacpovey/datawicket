use std::{borrow::Cow, rc::Rc, sync::Arc};

use gpui::{
    AnyView, App, AppContext, Div, ElementId, Entity, FontFeatures, FontWeight, Global, Hsla,
    InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window,
    accesskit::{Action, Role},
    div, px,
};
use gpui_component::{
    Colorize, Root, Theme, ThemeConfig, ThemeConfigColors, ThemeMode,
    highlighter::HighlightThemeStyle,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

use crate::tokens::{ActiveTokens, CONTROL_RADIUS, Tokens};

const UI_FONT: &str = "Inter";
const CODE_FONT: &str = "JetBrains Mono";

/// gpui-component sizes its text at 14/16 of this, which makes it the 13 px in the plan.
const REM_SIZE: f32 = 13. * 16. / 14.;

const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
];

#[derive(Debug, Error)]
pub enum UiError {
    #[error("the bundled fonts could not be loaded: {reason}")]
    Fonts { reason: String },
    #[error("the editor colours could not be set")]
    EditorColors(#[from] serde_json::Error),
}

/// Loads the fonts and themes. Call once, before the first window.
pub fn init(cx: &mut App) -> Result<(), UiError> {
    let dark = widget_theme(ThemeMode::Dark, &Tokens::dark())?;
    let light = widget_theme(ThemeMode::Light, &Tokens::light())?;
    cx.text_system()
        .add_fonts(FONTS.iter().map(|font| Cow::Borrowed(*font)).collect())
        .map_err(|error| UiError::Fonts {
            reason: error.to_string(),
        })?;
    gpui_component::init(cx);
    let theme = Theme::global_mut(cx);
    theme.dark_theme = Rc::new(dark);
    theme.light_theme = Rc::new(light);
    // A tinted border instead, as in the mock-ups. Lists would cut a ring off.
    theme.focus_ring = false;
    Appearance::default().choose(cx);
    Ok(())
}

fn widget_theme(mode: ThemeMode, tokens: &Tokens) -> Result<ThemeConfig, UiError> {
    let mut theme = ThemeConfig::default();
    theme.name = match mode {
        ThemeMode::Dark => "DataWicket Dark".into(),
        ThemeMode::Light => "DataWicket Light".into(),
    };
    theme.mode = mode;
    theme.font_size = Some(REM_SIZE);
    theme.font_family = Some(UI_FONT.into());
    theme.mono_font_family = Some(CODE_FONT.into());
    theme.mono_font_size = Some(13.);
    theme.radius = Some(CONTROL_RADIUS.into());
    theme.radius_lg = Some(9);
    theme.colors = widget_colors(tokens);
    theme.highlight = Some(editor_colors(tokens)?);
    Ok(theme)
}

/// gpui-component derives every colour left out here from these.
fn widget_colors(tokens: &Tokens) -> ThemeConfigColors {
    let hex = |color: Hsla| Some(SharedString::from(color.to_hex()));
    let mut colors = ThemeConfigColors::default();
    colors.background = hex(tokens.background);
    colors.foreground = hex(tokens.text);
    colors.border = hex(tokens.line);
    colors.input = hex(tokens.strong_line);
    colors.muted = hex(tokens.raised);
    colors.muted_foreground = hex(tokens.muted);
    colors.primary = hex(tokens.text);
    colors.primary_foreground = hex(tokens.background);
    colors.secondary = hex(tokens.raised);
    colors.secondary_hover = hex(tokens.hover);
    colors.secondary_active = hex(tokens.selected);
    colors.accent = hex(tokens.selected);
    colors.popover = hex(tokens.popover);
    colors.sidebar = hex(tokens.sidebar);
    colors.ring = hex(tokens.accent);
    colors.caret = hex(tokens.accent);
    colors.link = hex(tokens.accent);
    colors.drag_border = hex(tokens.accent);
    colors.selection = hex(tokens.accent_background);
    colors.list_active = hex(tokens.selected);
    colors.list_hover = hex(tokens.hover);
    colors.tab_foreground = hex(tokens.muted);
    colors.tab_active = hex(tokens.selected);
    colors.danger = hex(tokens.red);
    colors.warning = hex(tokens.amber);
    colors.success = hex(tokens.green);
    colors.info = hex(tokens.accent);
    colors
}

fn editor_colors(tokens: &Tokens) -> Result<HighlightThemeStyle, serde_json::Error> {
    let color = |color: Hsla| json!({ "color": color.to_hex() });
    serde_json::from_value(json!({
        "editor.background": tokens.background.to_hex(),
        "editor.foreground": tokens.text.to_hex(),
        "editor.active_line.background": tokens.hover.to_hex(),
        "editor.line_number": tokens.dim.to_hex(),
        "editor.active_line_number": tokens.text.to_hex(),
        "error": tokens.red.to_hex(),
        "warning": tokens.amber.to_hex(),
        "hint": tokens.dim.to_hex(),
        "hint.background": tokens.popover.to_hex(),
        "hint.border": tokens.strong_line.to_hex(),
        "syntax": {
            "keyword": color(tokens.code_keyword),
            "string": color(tokens.code_string),
            "number": color(tokens.code_number),
            "function": color(tokens.code_function),
            "comment": color(tokens.dim),
        },
    }))
}

/// The theme of every window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    /// Dark or light, as macOS is now.
    #[default]
    System,
    Light,
    Dark,
}

impl Global for Appearance {}

impl Appearance {
    pub fn current(cx: &App) -> Self {
        *cx.global::<Self>()
    }

    /// Changes every open window at once, and the ones that open later.
    pub fn choose(self, cx: &mut App) {
        cx.set_global(self);
        self.show(None, cx);
    }

    fn show(self, window: Option<&mut Window>, cx: &mut App) {
        match self {
            Self::System => Theme::sync_system_appearance(window, cx),
            Self::Light => Theme::change(ThemeMode::Light, window, cx),
            Self::Dark => Theme::change(ThemeMode::Dark, window, cx),
        }
    }
}

/// The first view of every window. The system's dark or light setting may have changed while no
/// window was open.
pub fn window_root(view: impl Into<AnyView>, window: &mut Window, cx: &mut App) -> Entity<Root> {
    Appearance::current(cx).show(Some(window), cx);
    window
        .observe_window_appearance(|window, cx| Appearance::current(cx).show(Some(window), cx))
        .detach();
    cx.new(|cx| Root::new(view, window, cx))
}

pub fn window_surface(cx: &App) -> Div {
    let tokens = cx.tokens();
    div()
        .size_full()
        .bg(tokens.background)
        .text_color(tokens.text)
        .font_family(UI_FONT)
        .font_features(interface_features())
        .text_size(px(13.))
        .line_height(px(20.))
}

/// Inter's l with a tail and round quotes, which keep l, I and 1 apart.
fn interface_features() -> FontFeatures {
    FontFeatures(Arc::new(vec![("cv05".into(), 1), ("ss03".into(), 1)]))
}

/// Values and identifiers. Ligatures are off, so `!=` stays two characters.
pub fn code_text(text: impl IntoElement) -> Div {
    div()
        .font_family(CODE_FONT)
        .font_features(FontFeatures::disable_ligatures())
        .text_size(px(12.5))
        .child(text)
}

/// For text that says something with its colour or its place. A screen reader gets `words` instead.
/// They have to come from the same value as what is shown. Other text only needs `gpui::text!`.
pub fn read_as(
    (id, words): (impl Into<ElementId>, impl Into<SharedString>),
    shown: Div,
) -> Stateful<Div> {
    shown.id(id).role(Role::Label).aria_value(words)
}

/// For what can be scrolled out of view. When a screen reader presses something, GPUI clicks where
/// its middle would be, and out of view that is something else, such as a button that approves.
pub fn on_press(
    element: Stateful<Div>,
    act: impl Fn(&(), &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let act = Rc::new(act);
    let press = Rc::clone(&act);
    element
        .on_click(move |_, window, cx| act(&(), window, cx))
        .on_a11y_action(Action::Click, move |_, window, cx| press(&(), window, cx))
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(18.))
        .line_height(px(26.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}
