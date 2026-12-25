use datawicket_ui::{
    ActiveTokens, CONTROL_HEIGHT, CONTROL_RADIUS, FocusRing, Icon, IconName, Selection, Tokens,
};
use gpui::{
    Action, App, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, accesskit::Role, div,
    prelude::FluentBuilder, px,
};

use crate::{
    actions::{
        SearchOrJump, ShowAgents, ShowApprovals, ShowHistory, ShowSavedQueries, ShowSettings,
        shortcut_of,
    },
    shell::Page,
};

/// What is above the connections.
pub fn top((shell, waiting): (&FocusHandle, usize), in_front: Option<Page>) -> Div {
    let queries = (IconName::Bookmark, "Saved queries");
    rows([
        SidebarRow::new((IconName::Search, "Search or jump to"), SearchOrJump, shell),
        SidebarRow::new((IconName::Inbox, "Approvals"), ShowApprovals, shell)
            .badge(waiting)
            .selection((in_front == Some(Page::Approvals)).into()),
        SidebarRow::new((IconName::Clock, "History"), ShowHistory, shell)
            .selection((in_front == Some(Page::History)).into()),
        SidebarRow::new(queries, ShowSavedQueries, shell)
            .selection((in_front == Some(Page::SavedQueries)).into()),
    ])
}

/// What is below them.
pub fn bottom((shell, agents): (&FocusHandle, String), in_front: Option<Page>) -> Div {
    let settings = (IconName::Settings, "Settings");
    rows([
        SidebarRow::new((IconName::Agent, "Agents"), ShowAgents, shell)
            .detail(agents)
            .selection((in_front == Some(Page::Agents)).into()),
        SidebarRow::new(settings, ShowSettings, shell)
            .selection((in_front == Some(Page::Settings)).into()),
    ])
}

fn rows(rows: impl IntoIterator<Item = SidebarRow>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.))
        .px(px(8.))
        .children(rows)
}

/// Runs an action. Faded while nothing handles it.
#[derive(IntoElement)]
struct SidebarRow {
    icon: IconName,
    label: &'static str,
    /// Below the label.
    detail: Option<String>,
    /// How many things wait for the person. Not shown when there are none.
    badge: usize,
    action: Box<dyn Action>,
    /// Rows act on what the shell handles, whatever has the keyboard now.
    shell: FocusHandle,
    selection: Selection,
}

impl SidebarRow {
    fn new(
        (icon, label): (IconName, &'static str),
        action: impl Action,
        shell: &FocusHandle,
    ) -> Self {
        Self {
            icon,
            label,
            detail: None,
            badge: 0,
            action: Box::new(action),
            shell: shell.clone(),
            selection: Selection::Unselected,
        }
    }

    fn detail(self, detail: String) -> Self {
        Self {
            detail: Some(detail),
            ..self
        }
    }

    fn badge(self, badge: usize) -> Self {
        Self { badge, ..self }
    }

    fn selection(self, selection: Selection) -> Self {
        Self { selection, ..self }
    }
}

fn second_line(detail: String, tokens: &Tokens) -> Div {
    div()
        .truncate()
        .text_size(px(11.5))
        .line_height(px(15.))
        .text_color(tokens.dim)
        .child(detail)
}

fn badge(count: usize, tokens: &Tokens) -> Div {
    div()
        .min_w(px(18.))
        .h(px(18.))
        .px(px(5.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(tokens.accent)
        .text_color(tokens.background)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(count.to_string())
}

impl RenderOnce for SidebarRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let shortcut = shortcut_of(self.action.as_ref(), window);
        let is_available = window.is_action_available_in(self.action.as_ref(), &self.shell, cx);
        let (height, name) = match &self.detail {
            None => (CONTROL_HEIGHT, self.label.into()),
            Some(detail) => (px(40.), format!("{}, {detail}", self.label).into()),
        };
        let name: SharedString = match self.badge {
            0 => name,
            waiting => format!("{name}, {waiting} waiting for you").into(),
        };
        let detail = self.detail.map(|detail| second_line(detail, tokens));
        let label = div().truncate().line_height(px(17.)).child(self.label);
        let row = div()
            .id(self.label)
            .role(Role::Button)
            .aria_label(name)
            .h(height)
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(CONTROL_RADIUS)
            .text_color(tokens.muted)
            .child(Icon::from(self.icon))
            .child(div().flex_1().min_w_0().child(label).children(detail))
            .children((self.badge > 0).then(|| badge(self.badge, tokens)))
            .when_some(shortcut.filter(|_| self.badge == 0), |row, shortcut| {
                row.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens.dim)
                        .child(shortcut),
                )
            });
        if is_available {
            row.focus_ring(tokens)
                .map(|row| match self.selection {
                    Selection::Selected => row.bg(tokens.selected).text_color(tokens.text),
                    Selection::Unselected => row.hover(|style| style.bg(tokens.hover)),
                })
                .on_click(move |_, window, cx| {
                    window.dispatch_action(self.action.boxed_clone(), cx);
                })
        } else {
            row.opacity(0.5)
        }
    }
}
