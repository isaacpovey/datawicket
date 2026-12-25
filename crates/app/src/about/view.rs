use datawicket_core::APP_NAME;
use datawicket_ui::{
    ActiveTokens, Button, IconName, SegmentedControl, code_text, title, window_surface,
};
use gpui::{
    Context, Div, FocusHandle, InteractiveElement, IntoElement, ListAlignment, ListState,
    ParentElement, Render, SharedString, Styled, Window, div, list, px,
};

use crate::{
    actions::{CloseTab, CloseWindow, Minimize, Zoom},
    shell::{TITLE_BAR_HEIGHT, drag_area},
    updates::{THIS_VERSION, source_page},
};

const COPYRIGHT: &str = "Copyright © 2026 The DataWicket authors";
const TERMS: &str = "Free software under the GNU General Public License, version 3 or later. \
                     It comes with no warranty.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Text {
    Licence,
    /// Everything in the app that others wrote, made by `packaging/licences.sh`.
    ThirdParties,
}

impl Text {
    const fn whole(self) -> &'static str {
        match self {
            Self::Licence => include_str!("../../../../LICENSE"),
            Self::ThirdParties => include_str!("../../../../packaging/third-party-licences.txt"),
        }
    }
}

pub struct About {
    text: Text,
    lines: Vec<&'static str>,
    /// Only the lines in view are laid out, out of about ten thousand.
    list: ListState,
    focus: FocusHandle,
}

impl About {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let text = Text::Licence;
        let lines: Vec<_> = text.whole().lines().collect();
        Self {
            text,
            list: ListState::new(lines.len(), ListAlignment::Top, px(200.)),
            lines,
            focus,
        }
    }

    fn show(&mut self, text: Text, cx: &mut Context<Self>) {
        self.text = text;
        self.lines = text.whole().lines().collect();
        self.list.reset(self.lines.len());
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let source = Button::new("Source code of this version")
            .icon(IconName::ArrowUpRight)
            .on_click(|_, _, cx| cx.open_url(&source_page()));
        let choice = SegmentedControl::new("licences", self.text)
            .segment(Text::Licence, "Licence")
            .segment(Text::ThirdParties, "Third-party licences")
            .on_select(cx.listener(|about, text, _, cx| about.show(*text, cx)));
        div()
            .px(px(28.))
            .pt(px(10.))
            .pb(px(18.))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(14.))
            .child(
                div()
                    .child(title(APP_NAME))
                    .child(format!("Version {THIS_VERSION}"))
                    .child(
                        div()
                            .mt(px(8.))
                            .text_color(tokens.muted)
                            .child(COPYRIGHT)
                            .child(div().child(TERMS)),
                    ),
            )
            .child(source)
            .child(choice)
    }
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line = cx.processor(|about, position: usize, _, _| {
            let line = about.lines.get(position).copied().unwrap_or_default();
            code_text(SharedString::new_static(line))
                .px(px(28.))
                .min_h(px(20.))
                .into_any_element()
        });
        window_surface(cx)
            .track_focus(&self.focus)
            .on_action(|_: &CloseTab, window, _| window.remove_window())
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .flex()
            .flex_col()
            .child(drag_area().h(TITLE_BAR_HEIGHT))
            .child(self.header(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .py(px(12.))
                    .border_t_1()
                    .border_color(cx.tokens().line)
                    .child(list(self.list.clone(), line).size_full()),
            )
    }
}
