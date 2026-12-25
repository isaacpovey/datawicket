use datawicket_core::connection::Environment;
use datawicket_ui::{Icon, IconName};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, IntoElement, SharedString, Window,
};

use super::{
    Shell,
    view::{Content, OpenView, View},
};
use crate::{
    agents::AgentsPage, approvals::ApprovalsPage, history::HistoryPage, saved::SavedQueriesPage,
    services::Services, settings::SettingsPage,
};

/// What fills a tab and is there once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Agents,
    Approvals,
    History,
    SavedQueries,
    Settings,
}

enum OpenPage {
    Agents(Entity<AgentsPage>),
    Approvals(Entity<ApprovalsPage>),
    History(Entity<HistoryPage>),
    SavedQueries(Entity<SavedQueriesPage>),
    Settings(Entity<SettingsPage>),
}

pub fn open_page(
    page: Page,
    services: &Services,
    (window, cx): (&mut Window, &mut Context<Shell>),
) -> OpenView {
    let services = services.clone();
    let (view, changes) = match page {
        Page::Agents => {
            let page = cx.new(|cx| AgentsPage::new(services, cx));
            (OpenPage::Agents(page), Vec::new())
        }
        Page::Approvals => {
            let page = cx.new(|cx| ApprovalsPage::new(services, (window, cx)));
            (OpenPage::Approvals(page), Vec::new())
        }
        Page::History => {
            let page = cx.new(|cx| HistoryPage::new(services, (window, cx)));
            let changes = vec![
                cx.observe(&page, |_, _, cx| cx.notify()),
                cx.subscribe_in(&page, window, |shell, _, found, window, cx| {
                    shell.open_found(found, (window, cx));
                }),
            ];
            (OpenPage::History(page), changes)
        }
        Page::SavedQueries => {
            let page = cx.new(|cx| SavedQueriesPage::new(services, (window, cx)));
            let changes = vec![
                cx.subscribe_in(&page, window, |shell, _, found, window, cx| {
                    shell.open_found(found, (window, cx));
                }),
            ];
            (OpenPage::SavedQueries(page), changes)
        }
        Page::Settings => {
            let page = cx.new(|cx| SettingsPage::new(services, cx));
            (OpenPage::Settings(page), Vec::new())
        }
    };
    OpenView {
        view: Box::new(view),
        changes,
    }
}

impl View for OpenPage {
    fn title(&self, _: &App) -> SharedString {
        match self {
            Self::Agents(_) => "Agents",
            Self::Approvals(_) => "Approvals",
            Self::History(_) => "History",
            Self::SavedQueries(_) => "Saved queries",
            Self::Settings(_) => "Settings",
        }
        .into()
    }

    fn logo(&self, _: &App) -> Icon {
        match self {
            Self::Agents(_) => IconName::Agent,
            Self::Approvals(_) => IconName::Inbox,
            Self::History(_) => IconName::Clock,
            Self::SavedQueries(_) => IconName::Bookmark,
            Self::Settings(_) => IconName::Settings,
        }
        .into()
    }

    fn environment(&self, _: &App) -> Option<Environment> {
        None
    }

    fn content(&self, _: &App) -> Content {
        Content::default()
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        let keyboard = match self {
            Self::Agents(page) => page.focus_handle(cx),
            Self::Approvals(page) => {
                return page.update(cx, |page, cx| page.come_to_front((window, cx)));
            }
            Self::History(page) => page.focus_handle(cx),
            Self::SavedQueries(page) => page.focus_handle(cx),
            Self::Settings(page) => page.focus_handle(cx),
        };
        keyboard.focus(window, cx);
    }

    fn lost_on_close(&self, _: &App) -> Option<SharedString> {
        None
    }

    fn render(&self, _: &mut Window, _: &mut App) -> AnyElement {
        match self {
            Self::Agents(page) => page.clone().into_any_element(),
            Self::Approvals(page) => page.clone().into_any_element(),
            Self::History(page) => page.clone().into_any_element(),
            Self::SavedQueries(page) => page.clone().into_any_element(),
            Self::Settings(page) => page.clone().into_any_element(),
        }
    }

    fn footer(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        match self {
            Self::Agents(page) => Some(page.read(cx).keys((window, cx)).into_any_element()),
            Self::Approvals(_) => Some("↑↓ select   ⇞⇟ scroll".into_any_element()),
            Self::History(_) => Some("↵ open in a new tab".into_any_element()),
            Self::SavedQueries(_) => Some("↵ open   F2 rename   ⌘⌫ delete".into_any_element()),
            Self::Settings(_) => None,
        }
    }

    fn details(&self, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        match self {
            Self::Agents(page) => Some(page.read(cx).panel().into_any_element()),
            Self::Approvals(_) | Self::History(_) | Self::SavedQueries(_) | Self::Settings(_) => {
                None
            }
        }
    }
}
