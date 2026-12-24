use datawicket_store::Item;
use gpui::{AppContext, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};

use super::{Sidebar, rows::RowKey};

/// A name being typed over the old one.
pub struct Renaming {
    pub item: Item,
    pub input: Entity<InputState>,
    _events: Subscription,
}

impl Sidebar {
    pub(super) fn rename_just_made(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let made = self
            .just_made
            .take_if(|item| self.services.known.read(cx).tree.folder_of(*item).is_some());
        if let Some(item) = made {
            self.select(RowKey::Item(item), cx);
            self.rename(window, cx);
        }
    }

    pub(super) fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RowKey::Item(item)) = self.selected else {
            return;
        };
        let Some(name) = self.saved_name(item, cx) else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let events = cx.subscribe_in(
            &input,
            window,
            |sidebar, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    sidebar.finish_renaming(cx);
                    sidebar.list.focus(window, cx);
                }
                InputEvent::Blur => sidebar.finish_renaming(cx),
                InputEvent::Change | InputEvent::Focus => {}
            },
        );
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.renaming = Some(Renaming {
            item,
            input,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn cancel_renaming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            self.list.focus(window, cx);
            cx.notify();
        }
    }

    fn finish_renaming(&mut self, cx: &mut Context<Self>) {
        let Some(Renaming { item, input, .. }) = self.renaming.take() else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        if !name.is_empty() && self.saved_name(item, cx).is_some_and(|old| old != name) {
            self.rename_to((item, name), cx);
        }
        cx.notify();
    }

    fn saved_name(&self, item: Item, cx: &Context<Self>) -> Option<String> {
        match item {
            Item::Folder(id) => self.saved(cx).folder(id).map(|it| it.name.clone()),
            Item::Connection(id) => self
                .saved(cx)
                .connection(id)
                .map(|it| it.saved.name.clone()),
        }
    }
}
