use datawicket_store::Item;
use datawicket_ui::{ActiveTokens, CONTROL_RADIUS};
use gpui::{
    App, AppContext, Context, Div, DragMoveEvent, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use super::{
    Sidebar,
    landing::{Zone, dropped},
    rows::{Fold, FolderRow, Row},
};

/// A folder or connection on its way to another place.
#[derive(Clone)]
pub struct Dragged {
    pub item: Item,
    pub name: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(CONTROL_RADIUS)
            .border_1()
            .border_color(tokens.strong_line)
            .bg(tokens.popover)
            .text_color(tokens.text)
            .text_size(px(13.))
            .child(self.name.clone())
    }
}

pub fn draggable(element: Stateful<Div>, dragged: Dragged) -> Stateful<Div> {
    element.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
}

/// What something can be dropped next to, and how it is folded if it is a folder.
fn target_of(row: &Row) -> Option<(Item, Option<Fold>)> {
    match row {
        Row::Folder(FolderRow { id, fold, .. }) => Some((Item::Folder(*id), Some(*fold))),
        Row::Connection { id, .. } => Some((Item::Connection(*id), None)),
        Row::Object { .. } | Row::Note { .. } | Row::ChangedOutside(_) => None,
    }
}

impl Sidebar {
    pub(super) fn handle_drops(
        &self,
        (element, row): (Stateful<Div>, &Row),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let target = target_of(row);
        let tokens = cx.tokens();
        let line = div()
            .absolute()
            .left_0()
            .right_0()
            .h(px(2.))
            .bg(tokens.accent);
        element
            .relative()
            .on_drag_move(cx.listener(move |sidebar, event, _, cx| {
                sidebar.follow_drag((event, target), cx);
            }))
            .on_drop(cx.listener(|sidebar, dragged: &Dragged, _, cx| {
                if let Some(over) = sidebar.drop_at.take() {
                    sidebar.move_to(dropped(sidebar.saved(cx), dragged.item, over), cx);
                }
                cx.stop_propagation();
            }))
            .map(|element| match self.zone_over(target, cx) {
                Some(Zone::Before) => element.child(line.top_0()),
                Some(Zone::Into) => element.bg(tokens.accent_background).rounded(CONTROL_RADIUS),
                Some(Zone::After) => element.child(line.bottom_0()),
                None => element,
            })
    }

    fn zone_over(&self, target: Option<(Item, Option<Fold>)>, cx: &App) -> Option<Zone> {
        let (target, _) = target?;
        let (over, zone) = self.drop_at?;
        (over == target && cx.has_active_drag()).then_some(zone)
    }

    /// Every row hears of every move, also outside it.
    fn follow_drag(
        &mut self,
        (event, target): (&DragMoveEvent<Dragged>, Option<(Item, Option<Fold>)>),
        cx: &mut Context<Self>,
    ) {
        let pointer = event.event.position;
        if !event.bounds.contains(&pointer) {
            return;
        }
        let fraction = (pointer.y - event.bounds.top()) / event.bounds.size.height;
        let dragged = event.drag(cx).item;
        let lands = target
            .map(|(target, fold)| (target, Zone::over(fold, fraction)))
            .filter(|over| dropped(self.saved(cx), dragged, *over).is_some());
        if self.drop_at != lands {
            self.drop_at = lands;
            cx.notify();
        }
    }

    /// Dropped below the last row.
    pub(super) fn drop_at_the_end(&mut self, dragged: &Dragged, cx: &mut Context<Self>) {
        self.drop_at = None;
        self.move_into((dragged.item, None), cx);
    }
}
