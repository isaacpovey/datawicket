use std::sync::LazyLock;

use gpui::{App, BoxShadow, Hsla, Pixels, px, rgb, rgba};
use gpui_component::ActiveTheme;

/// Buttons, tabs and rows.
pub const CONTROL_HEIGHT: Pixels = px(28.);
pub const CONTROL_RADIUS: Pixels = px(6.);
/// What people type or pick in a form.
pub const FIELD_HEIGHT: Pixels = px(32.);
pub const FIELD_RADIUS: Pixels = px(7.);

static DARK: LazyLock<Tokens> = LazyLock::new(Tokens::dark);
static LIGHT: LazyLock<Tokens> = LazyLock::new(Tokens::light);

/// Shared colours for the light and dark themes.
#[derive(Debug, Clone, PartialEq)]
pub struct Tokens {
    pub background: Hsla,
    pub sidebar: Hsla,
    pub raised: Hsla,
    pub popover: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub line: Hsla,
    pub strong_line: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    pub accent_background: Hsla,
    pub red: Hsla,
    pub red_background: Hsla,
    pub amber: Hsla,
    pub amber_background: Hsla,
    pub green: Hsla,
    pub green_background: Hsla,
    pub code_keyword: Hsla,
    pub code_string: Hsla,
    pub code_number: Hsla,
    pub code_function: Hsla,
    pub postgresql: Hsla,
    pub mongodb: Hsla,
    pub sql_server: Hsla,
    pub claude: Hsla,
    /// Under what floats above the window.
    pub popover_shadow: [BoxShadow; 2],
}

impl Tokens {
    pub fn dark() -> Self {
        Self {
            background: rgb(0x111113).into(),
            sidebar: rgb(0x0c0c0e).into(),
            raised: rgb(0x19191c).into(),
            popover: rgb(0x1d1d21).into(),
            hover: rgb(0x1a1a1d).into(),
            selected: rgb(0x222227).into(),
            line: rgb(0x242428).into(),
            strong_line: rgb(0x303036).into(),
            text: rgb(0xececee).into(),
            muted: rgb(0xa3a3ab).into(),
            dim: rgb(0x85858e).into(),
            accent: rgb(0x7aa5ff).into(),
            accent_background: rgb(0x1b2740).into(),
            red: rgb(0xff7b6e).into(),
            red_background: rgb(0x321a18).into(),
            amber: rgb(0xe9b355).into(),
            amber_background: rgb(0x2e2412).into(),
            green: rgb(0x5fcb94).into(),
            green_background: rgb(0x13291f).into(),
            code_keyword: rgb(0x8db4ff).into(),
            code_string: rgb(0x94d3a4).into(),
            code_number: rgb(0xecb878).into(),
            code_function: rgb(0xd8c6ff).into(),
            postgresql: rgb(0x6b9bd1).into(),
            mongodb: rgb(0x4fb761).into(),
            sql_server: rgb(0xd58aa8).into(),
            claude: rgb(0xd97757).into(),
            popover_shadow: [
                BoxShadow::new(px(0.), px(12.), rgba(0x00000061).into()).blur_radius(px(32.)),
                BoxShadow::new(px(0.), px(2.), rgba(0x0000003d).into()).blur_radius(px(6.)),
            ],
        }
    }

    pub fn light() -> Self {
        Self {
            background: rgb(0xffffff).into(),
            sidebar: rgb(0xf7f7f8).into(),
            raised: rgb(0xf6f6f7).into(),
            popover: rgb(0xffffff).into(),
            hover: rgb(0xf3f3f4).into(),
            selected: rgb(0xebebed).into(),
            line: rgb(0xe8e8ea).into(),
            strong_line: rgb(0xd8d8dc).into(),
            text: rgb(0x1a1a1d).into(),
            muted: rgb(0x5c5c64).into(),
            dim: rgb(0x6e6e77).into(),
            accent: rgb(0x2d62d3).into(),
            accent_background: rgb(0xe6edfc).into(),
            red: rgb(0xc4382b).into(),
            red_background: rgb(0xfdecea).into(),
            amber: rgb(0x8f5e00).into(),
            amber_background: rgb(0xfbf0d9).into(),
            green: rgb(0x1d7a4b).into(),
            green_background: rgb(0xe2f4ea).into(),
            code_keyword: rgb(0x2d62d3).into(),
            code_string: rgb(0x1d7a4b).into(),
            code_number: rgb(0x9a5b00).into(),
            code_function: rgb(0x6c4bb8).into(),
            postgresql: rgb(0x336791).into(),
            mongodb: rgb(0x2f8a43).into(),
            sql_server: rgb(0xa23b64).into(),
            claude: rgb(0xc15f3c).into(),
            popover_shadow: [
                BoxShadow::new(px(0.), px(14.), rgba(0x14141e29).into()).blur_radius(px(36.)),
                BoxShadow::new(px(0.), px(2.), rgba(0x14141e14).into()).blur_radius(px(6.)),
            ],
        }
    }
}

pub trait ActiveTokens {
    /// The colours of the theme on screen now.
    fn tokens(&self) -> &'static Tokens;
}

impl ActiveTokens for App {
    fn tokens(&self) -> &'static Tokens {
        if self.theme().is_dark() {
            &DARK
        } else {
            &LIGHT
        }
    }
}
