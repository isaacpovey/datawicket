use datawicket_store::{RanByFilter, RunOutcome};
use datawicket_ui::{ConnectionLabel, PickerChip, SegmentedControl};
use gpui::{
    App, Context, Div, IntoElement, ParentElement, SharedString, Styled, WeakEntity, Window, div,
    px,
};
use gpui_component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};

use super::{HistoryPage, view::outcome_word};
use crate::{search_list::search_box, services::KnownConnection};

const ANY_CONNECTION: &str = "Any connection";
const ANY_OUTCOME: &str = "Any outcome";

const OUTCOMES: [Option<RunOutcome>; 6] = [
    None,
    Some(RunOutcome::Succeeded),
    Some(RunOutcome::Failed),
    Some(RunOutcome::Cancelled),
    Some(RunOutcome::Refused),
    Some(RunOutcome::Lost),
];

impl HistoryPage {
    pub(super) fn filters(&self, cx: &mut Context<Self>) -> Div {
        let ran_by = SegmentedControl::new("ran by", self.ran_by)
            .segment(RanByFilter::Anyone, "Everyone")
            .segment(RanByFilter::You, "You")
            .segment(RanByFilter::Agents, "Agents")
            .on_select(cx.listener(|page, ran_by, _, cx| {
                page.ran_by = *ran_by;
                page.show_from_the_top(cx);
            }));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(search_box((&self.search, "Search history"), cx))
            .child(self.connection_filter(cx))
            .child(self.outcome_filter(cx))
            .child(ran_by)
    }

    fn connection_filter(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let known = self.services.known.clone();
        let chosen = self.connection.and_then(|id| known.read(cx).find(id));
        let label = match chosen {
            Some(connection) => ConnectionLabel::new("chosen", connection.face.clone())
                .gap(px(5.))
                .into_any_element(),
            None => ANY_CONNECTION.into_any_element(),
        };
        let page = cx.weak_entity();
        PickerChip::new("Connection", label).dropdown_menu(move |menu, _, cx| {
            let any = choice(PopupMenuItem::new(ANY_CONNECTION), &page, |page| {
                page.connection = None;
            });
            let connections = known.read(cx).tree.connections.iter();
            let items = connections.map(|connection| connection_item(connection, &page));
            items.fold(menu.scrollable(true).item(any), PopupMenu::item)
        })
    }

    fn outcome_filter(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = self.outcome.map_or(ANY_OUTCOME, outcome_word);
        let page = cx.weak_entity();
        PickerChip::new("Outcome", label).dropdown_menu(move |menu, _, _| {
            let items = OUTCOMES
                .into_iter()
                .map(|outcome| outcome_item(outcome, &page));
            items.fold(menu, PopupMenu::item)
        })
    }
}

fn outcome_item(outcome: Option<RunOutcome>, page: &WeakEntity<HistoryPage>) -> PopupMenuItem {
    let item = PopupMenuItem::new(outcome.map_or(ANY_OUTCOME, outcome_word));
    choice(item, page, move |page| page.outcome = outcome)
}

fn connection_item(connection: &KnownConnection, page: &WeakEntity<HistoryPage>) -> PopupMenuItem {
    let (id, face) = (connection.id, connection.face.clone());
    let item = PopupMenuItem::element(move |_: &mut Window, _: &mut App| {
        ConnectionLabel::new(SharedString::from(id.0.to_string()), face.clone())
    });
    choice(item, page, move |page| page.connection = Some(id))
}

fn choice(
    item: PopupMenuItem,
    page: &WeakEntity<HistoryPage>,
    choose: impl Fn(&mut HistoryPage) + 'static,
) -> PopupMenuItem {
    let page = page.clone();
    item.on_click(move |_, _, cx| {
        // The page was closed.
        page.update(cx, |page, cx| {
            choose(page);
            page.show_from_the_top(cx);
        })
        .unwrap_or(());
    })
}
