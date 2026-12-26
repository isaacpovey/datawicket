use std::collections::BTreeSet;

use datawicket_core::connection::{ConnectionId, FolderId, TabId};
use datawicket_store::{SavedQueryId, TabKind as SavedKind};
use gpui::{Pixels, WindowBounds, px};
use gpui_component::input::Rope;

/// What comes back when the window is opened again.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedLayout {
    /// Counted from the corner of the display it is on.
    pub window: Option<WindowBounds>,
    /// The id of that display, which stays the same after a restart.
    pub display: Option<String>,
    pub sidebar: Panel,
    pub details: Panel,
    pub tabs: Vec<SavedTab>,
    /// Position of the tab in front.
    pub active_tab: usize,
    pub collapsed_folders: BTreeSet<FolderId>,
}

impl Default for SavedLayout {
    fn default() -> Self {
        Self {
            window: None,
            display: None,
            sidebar: Panel::shown(px(248.)),
            details: Panel {
                visibility: Visibility::Hidden,
                ..Panel::shown(px(320.))
            },
            tabs: Vec::new(),
            active_tab: 0,
            collapsed_folders: BTreeSet::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedTab {
    pub id: TabId,
    pub kind: TabKind,
    pub connection: Option<ConnectionId>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub text: Rope,
    /// The one ⌘S writes to.
    pub saved_query: Option<SavedQueryId>,
}

impl SavedTab {
    pub fn new(kind: TabKind) -> Self {
        Self {
            id: TabId::generate(),
            kind,
            connection: None,
            database: None,
            schema: None,
            text: Rope::new(),
            saved_query: None,
        }
    }
}

/// The kinds of view that can be opened again from what was saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    Console,
}

impl TabKind {
    const ALL: [Self; 1] = [Self::Console];

    /// Saved in the store, so never change one.
    pub fn id(self) -> SavedKind {
        let id = match self {
            Self::Console => "console",
        };
        SavedKind(id.to_owned())
    }

    pub fn find(id: &SavedKind) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == *id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Panel {
    pub width: Pixels,
    pub visibility: Visibility,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Shown,
    Hidden,
}

impl Panel {
    fn shown(width: Pixels) -> Self {
        Self {
            width,
            visibility: Visibility::Shown,
        }
    }

    pub fn is_shown(self) -> bool {
        self.visibility == Visibility::Shown
    }

    pub fn toggled(self) -> Self {
        let visibility = match self.visibility {
            Visibility::Shown => Visibility::Hidden,
            Visibility::Hidden => Visibility::Shown,
        };
        Self { visibility, ..self }
    }

    /// A hidden panel keeps its width for when it is shown again.
    pub fn resized(self, width: Pixels) -> Self {
        match self.visibility {
            Visibility::Shown => Self { width, ..self },
            Visibility::Hidden => self,
        }
    }
}
