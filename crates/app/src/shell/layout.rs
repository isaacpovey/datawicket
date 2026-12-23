use datawicket_core::connection::TabId;
use gpui::{Pixels, WindowBounds, px};

/// What comes back when the window is opened again.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedLayout {
    pub window: Option<WindowBounds>,
    pub sidebar: Panel,
    pub details: Panel,
    pub tabs: Vec<SavedTab>,
    /// Position of the tab in front.
    pub active_tab: usize,
}

impl Default for SavedLayout {
    fn default() -> Self {
        Self {
            window: None,
            sidebar: Panel::shown(px(248.)),
            details: Panel {
                visibility: Visibility::Hidden,
                ..Panel::shown(px(320.))
            },
            tabs: Vec::new(),
            active_tab: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedTab {
    pub id: TabId,
    pub kind: TabKind,
}

/// The kinds of view that can be opened again from what was saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    Query,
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
