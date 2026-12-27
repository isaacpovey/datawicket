use datawicket_core::{catalog::ObjectRef, engine::Language};
use gpui::{App, AppContext, Entity, Subscription};
use gpui_component::input::{EditorState, InputEvent};

use super::{InWindow, ask::Question, reading::Reach};
use crate::{
    complete::{Completion, mongo::filter_lead, sql::condition_lead},
    services::KnownConnection,
};

/// Where a condition is typed. It runs with Return.
pub struct FilterBox {
    pub editor: Entity<EditorState>,
    pub completion: Entity<Completion>,
    /// What the engine itself puts before a condition.
    pub lead: Option<&'static str>,
    _typing: Subscription,
}

impl FilterBox {
    pub fn new(
        (known, object): (&KnownConnection, &ObjectRef),
        (window, cx): InWindow<'_, '_>,
    ) -> Self {
        let language = known.engine.descriptor().language;
        let (grammar, lead, start, example) = match language {
            Language::Sql => (
                "sql",
                Some("where"),
                condition_lead(object),
                "Filter, such as id = 1",
            ),
            Language::JavaScript => (
                "javascript",
                None,
                filter_lead(object),
                "Filter, such as { _id: 1 }",
            ),
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(grammar)
                .submit_on_enter(true)
                .line_number(false)
                .active_line_only_when_focused(true)
                .folding(false)
                .indent_guides(false)
                .soft_wrap(false)
                .placeholder(example)
        });
        let completion = cx.new(|cx| Completion::new(editor.clone(), cx));
        completion.update(cx, |completion, cx| {
            completion.complete_after(start);
            completion.set_database(object.path.first().cloned().unwrap_or_default(), cx);
        });
        let typing = cx.subscribe_in(&editor, window, |view, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => view.apply_filter((window, cx)),
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
            InputEvent::Change => {}
        });
        Self {
            editor,
            completion,
            lead,
            _typing: typing,
        }
    }

    /// `None` when there is nothing in it.
    pub fn typed(&self, cx: &App) -> Option<String> {
        let text = self.editor.read(cx).text().to_string();
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    pub fn show(&self, filter: &str, (window, cx): InWindow<'_, '_>) {
        let filter = filter.to_owned();
        self.editor
            .update(cx, |editor, cx| editor.set_value(filter, window, cx));
    }
}

impl super::DataView {
    pub(super) fn suggest_columns(&self, cx: &mut gpui::Context<Self>) {
        let Some(known) = self.known(cx) else { return };
        let language = known.engine.descriptor().language;
        let names = self
            .services
            .suggested
            .update(cx, |all, cx| all.on((&self.connection, language, None), cx));
        self.filter.completion.update(cx, |completion, cx| {
            completion.suggest_from(Some(names), cx)
        });
    }

    pub(super) fn apply_filter(&mut self, (window, cx): InWindow<'_, '_>) {
        let filter = self.filter.typed(cx);
        self.look_at(
            Question {
                filter,
                sort: self.wanted.sort.clone(),
            },
            (window, cx),
        );
    }

    /// Reads other rows, or the same in another order.
    pub(super) fn look_at(&mut self, question: Question, (window, cx): InWindow<'_, '_>) {
        self.unless_unsaved(
            move |view, window, cx| {
                view.read((question.clone(), Reach::Start), (window, cx));
            },
            (window, cx),
        );
    }
}
