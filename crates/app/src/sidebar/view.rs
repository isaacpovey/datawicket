use std::ops::Range;

use datawicket_ui::{ActiveTokens, Button, Icon, IconName};
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, accesskit::Role, div, prelude::FluentBuilder, px,
    uniform_list,
};
use gpui_component::{input::Escape, menu::ContextMenuExt};

use super::{
    Sidebar,
    drag::Dragged,
    keys::{
        CONTEXT, ClearFilter, Delete, Duplicate, EditConnection, FoldUp, MoveOnePlace,
        OpenSelected, Rename, SelectAbove, SelectBelow, ShortenFilter, Unfold,
    },
    menu::context_menu,
    navigation,
};
use crate::{
    actions::{CancelRun, NewConnection, NewFolder, OpenStructure, button_for},
    agents, approvals,
    palette::OpenAs,
    shell::{TITLE_BAR_HEIGHT, drag_area},
};

impl Sidebar {
    fn header(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let title = match self.filter.is_empty() {
            true => div().child("Connections"),
            false => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(tokens.text)
                .child(Icon::from(IconName::Search).size(px(12.)))
                .child(div().min_w_0().truncate().child(self.filter.clone())),
        };
        let clear = Button::icon_only(IconName::Close, "Show everything")
            .shortcut("esc")
            .on_click(cx.listener(|sidebar, _, _, cx| sidebar.filter_by(String::new(), cx)));
        let add = |button| button_for(NewConnection, button, window);
        div()
            .h(px(44.))
            .pl(px(16.))
            .pr(px(9.))
            .pt(px(12.))
            .flex_none()
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(tokens.dim)
            .child(title.flex_1().min_w_0())
            .map(|header| {
                if !self.filter.is_empty() {
                    return header.child(small(clear));
                }
                header
                    .when(!self.saved(cx).is_empty(), |header| {
                        let folder = Button::icon_only(IconName::Folder, "New folder");
                        header.child(small(button_for(NewFolder, folder, window)))
                    })
                    .child(small(add(Button::icon_only(
                        IconName::Plus,
                        "New connection",
                    ))))
            })
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            let words = match self.filter.is_empty() {
                true => "None yet",
                false => "Nothing matches",
            };
            return div()
                .px(px(8.))
                .text_color(cx.tokens().dim)
                .child(words)
                .into_any_element();
        }
        let rows = cx.processor(|sidebar, range: Range<usize>, window, cx| {
            range
                .filter_map(|position| sidebar.rows.get(position).cloned())
                .map(|row| sidebar.render_row(&row, (window, cx)))
                .collect::<Vec<_>>()
        });
        // Another id forgets which row was about to show its name, which would cover the menu.
        uniform_list(("connections", self.menus), self.rows.len(), rows)
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
    }

    /// What the keys do while the list has the keyboard.
    fn with_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|sidebar, _: &SelectAbove, _, cx| sidebar.select_above(cx)))
            .on_action(cx.listener(|sidebar, _: &SelectBelow, _, cx| sidebar.select_below(cx)))
            .on_action(cx.listener(|sidebar, _: &Unfold, _, cx| sidebar.unfold(cx)))
            .on_action(cx.listener(|sidebar, _: &FoldUp, _, cx| sidebar.fold_up(cx)))
            .on_action(cx.listener(|sidebar, _: &OpenSelected, _, cx| sidebar.activate(cx)))
            .on_action(cx.listener(|sidebar, _: &OpenStructure, _, cx| {
                sidebar.open_object(OpenAs::Structure, cx);
            }))
            .on_action(cx.listener(|sidebar, _: &EditConnection, _, cx| sidebar.edit(cx)))
            .on_action(cx.listener(|sidebar, _: &Rename, window, cx| sidebar.rename(window, cx)))
            .on_action(cx.listener(|sidebar, _: &Duplicate, _, cx| sidebar.duplicate(cx)))
            .on_action(cx.listener(|sidebar, _: &Delete, window, cx| sidebar.delete(window, cx)))
            .on_action(cx.listener(|sidebar, step: &MoveOnePlace, _, cx| {
                sidebar.move_one_place(step.0, cx);
            }))
            .on_action(cx.listener(|sidebar, _: &ShortenFilter, _, cx| sidebar.shorten_filter(cx)))
            .on_action(cx.listener(|sidebar, _: &ClearFilter, _, cx| {
                sidebar.filter_by(String::new(), cx);
            }))
            .on_key_down(cx.listener(|sidebar, event, _, cx| sidebar.type_into_filter(event, cx)))
    }

    fn bottom(&self, cx: &App) -> Div {
        let agents = approvals::who_waits(self.services.waiting.read(cx))
            .unwrap_or_else(|| agents::in_short(&self.services, cx));
        navigation::bottom((&self.shell, agents), self.page())
            .py(px(8.))
            .border_t_1()
            .border_color(cx.tokens().line)
    }
}

fn small(button: Button) -> Button {
    button.size(px(24.))
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let sidebar = cx.entity();
        let context = match self.renaming {
            Some(_) => format!("{CONTEXT} Renaming"),
            None => CONTEXT.to_owned(),
        };
        let list = div()
            .id("connection list")
            .role(Role::Tree)
            .aria_label("Connections")
            .size_full()
            .px(px(8.))
            .track_focus(&self.list)
            .on_drop(cx.listener(|sidebar, dragged: &Dragged, _, cx| {
                sidebar.drop_at_the_end(dragged, cx);
            }))
            .child(self.list(cx))
            .context_menu(move |menu, window, cx| context_menu(&sidebar, menu, (window, cx)));
        let connections = div()
            .key_context(context.as_str())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.header(window, cx))
            .child(div().flex_1().min_h_0().child(list));
        let waiting = self.services.waiting.read(cx).questions().len();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.sidebar)
            .child(drag_area().h(TITLE_BAR_HEIGHT))
            .child(navigation::top((&self.shell, waiting), self.page()))
            .child(
                Self::with_actions(connections, cx)
                    .when(self.renaming.is_some(), |it| {
                        it.on_action(cx.listener(|sidebar, _: &Escape, window, cx| {
                            sidebar.cancel_renaming(window, cx);
                        }))
                    })
                    .when_some(self.waits_for_browser(), |it, id| {
                        it.on_action(cx.listener(move |sidebar, _: &CancelRun, _, cx| {
                            sidebar.close_up(id, cx);
                        }))
                    }),
            )
            .child(self.update.clone())
            .child(self.bottom(cx))
    }
}
