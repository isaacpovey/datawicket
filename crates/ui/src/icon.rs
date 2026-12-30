use std::borrow::Cow;

use gpui::{
    App, AssetSource, Hsla, IntoElement, Pixels, RenderOnce, SharedString, Styled, Window, px, svg,
};
use thiserror::Error;

use crate::tokens::{ActiveTokens, Tokens};

macro_rules! icons {
    ($($name:ident => $file:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum IconName { $($name,)* }

        impl IconName {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            fn path(self) -> &'static str {
                match self { $(Self::$name => concat!("icons/", $file, ".svg"),)* }
            }
        }

        const ICON_FILES: &[(&str, &[u8])] = &[$((
            concat!("icons/", $file, ".svg"),
            include_bytes!(concat!("../assets/icons/", $file, ".svg")),
        ),)*];
    };
}

icons! {
    Agent => "agent",
    ArrowUpRight => "arrow-up-right",
    Bell => "bell",
    Bookmark => "bookmark",
    Braces => "braces",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronRight => "chevron-right",
    Clock => "clock",
    Close => "close",
    Database => "database",
    DetailsPanel => "details-panel",
    Eye => "eye",
    Filter => "filter",
    Folder => "folder",
    Grip => "grip",
    Inbox => "inbox",
    Key => "key",
    Link => "link",
    Lock => "lock",
    More => "more",
    Play => "play",
    Plus => "plus",
    Search => "search",
    Settings => "settings",
    Shield => "shield",
    Table => "table",
    Terminal => "terminal",
}

const POSTGRESQL_PATH: &str = "logos/postgresql.svg";
const MONGODB_PATH: &str = "logos/mongodb.svg";
const SQL_SERVER_PATH: &str = "logos/sqlserver.svg";
const CLAUDE_CODE_PATH: &str = "logos/claude-code.svg";
const CODEX_PATH: &str = "logos/openai.svg";
const CURSOR_PATH: &str = "logos/cursor.svg";
const T3_CODE_PATH: &str = "logos/t3-code.svg";
const LOGO_FILES: &[(&str, &[u8])] = &[
    (
        POSTGRESQL_PATH,
        include_bytes!("../assets/logos/postgresql.svg"),
    ),
    (MONGODB_PATH, include_bytes!("../assets/logos/mongodb.svg")),
    (
        SQL_SERVER_PATH,
        include_bytes!("../assets/logos/sqlserver.svg"),
    ),
    (
        CLAUDE_CODE_PATH,
        include_bytes!("../assets/logos/claude-code.svg"),
    ),
    (CODEX_PATH, include_bytes!("../assets/logos/openai.svg")),
    (CURSOR_PATH, include_bytes!("../assets/logos/cursor.svg")),
    (T3_CODE_PATH, include_bytes!("../assets/logos/t3-code.svg")),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Logo {
    PostgreSql,
    MongoDb,
    SqlServer,
    ClaudeCode,
    Codex,
    Cursor,
    T3Code,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("there is no logo called \"{0}\"")]
pub struct UnknownLogo(String);

impl TryFrom<&str> for Logo {
    type Error = UnknownLogo;

    /// Takes the `logo` key of an engine's descriptor.
    fn try_from(key: &str) -> Result<Self, UnknownLogo> {
        match key {
            "postgres" => Ok(Self::PostgreSql),
            "mongo" => Ok(Self::MongoDb),
            "sqlserver" => Ok(Self::SqlServer),
            _ => Err(UnknownLogo(key.to_owned())),
        }
    }
}

impl Logo {
    pub fn word(self) -> &'static str {
        match self {
            Self::PostgreSql => "PostgreSQL",
            Self::MongoDb => "MongoDB",
            Self::SqlServer => "SQL Server",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::T3Code => "T3 Code",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::PostgreSql => POSTGRESQL_PATH,
            Self::MongoDb => MONGODB_PATH,
            Self::SqlServer => SQL_SERVER_PATH,
            Self::ClaudeCode => CLAUDE_CODE_PATH,
            Self::Codex => CODEX_PATH,
            Self::Cursor => CURSOR_PATH,
            Self::T3Code => T3_CODE_PATH,
        }
    }

    fn color(self, tokens: &Tokens) -> Hsla {
        match self {
            Self::PostgreSql => tokens.postgresql,
            Self::MongoDb => tokens.mongodb,
            Self::SqlServer => tokens.sql_server,
            Self::ClaudeCode => tokens.claude,
            // Black or white.
            Self::Codex | Self::Cursor | Self::T3Code => tokens.text,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picture {
    Outline(IconName),
    Brand(Logo),
}

/// An outline icon in the colour of the text around it, or a logo in its own colour.
#[derive(Debug, Clone, Copy, PartialEq, IntoElement)]
pub struct Icon {
    picture: Picture,
    size: Pixels,
}

impl From<IconName> for Icon {
    fn from(name: IconName) -> Self {
        Self {
            picture: Picture::Outline(name),
            size: px(16.),
        }
    }
}

impl From<Logo> for Icon {
    fn from(logo: Logo) -> Self {
        Self {
            picture: Picture::Brand(logo),
            size: px(15.),
        }
    }
}

impl Icon {
    pub fn size(self, size: Pixels) -> Self {
        Self { size, ..self }
    }
}

impl RenderOnce for Icon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (path, color) = match self.picture {
            Picture::Outline(name) => (name.path(), window.text_style().color),
            Picture::Brand(logo) => (logo.path(), logo.color(cx.tokens())),
        };
        svg()
            .path(path)
            .size(self.size)
            .flex_none()
            .text_color(color)
    }
}

/// Serves the icons and logos in this crate to GPUI.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(asset_files()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(bytes)))
    }

    fn list(&self, prefix: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(asset_files()
            .filter(|(name, _)| name.starts_with(prefix))
            .map(|(name, _)| name.into())
            .collect())
    }
}

fn asset_files() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    ICON_FILES.iter().chain(LOGO_FILES).copied()
}
