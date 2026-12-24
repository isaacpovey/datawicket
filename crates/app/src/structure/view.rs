use datawicket_core::{connection::Environment, engine::Language};
use datawicket_ui::{
    ActiveTokens, Availability, Button, ButtonKind, EmptyState, ErrorState, Icon, IconName,
    SegmentedControl,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, FontFeatures, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, relative,
};
use gpui_component::input::Editor;

use super::{
    Copying, SearchBox, Structure, WaitsFor, content::Page, keys::LIST, listing::Listing,
    trouble::Trouble,
};
use crate::{
    actions::{CopyAsSql, Find, Refresh, with_shortcut},
    console::{count, line_numbers},
    search_list::{Leave, OpenSelected, SelectNext, SelectPrevious, Step, key_context, search_box},
    shell::{Content, View},
};

impl View for Entity<Structure> {
    fn title(&self, cx: &App) -> SharedString {
        self.read(cx).name()
    }

    fn logo(&self, cx: &App) -> Icon {
        let known = self.read(cx).known(cx);
        known.map_or_else(|| IconName::Table.into(), |it| it.face.logo.into())
    }

    fn environment(&self, cx: &App) -> Option<Environment> {
        Some(self.read(cx).known(cx)?.environment)
    }

    fn content(&self, cx: &App) -> Content {
        Content {
            connection: self.read(cx).known(cx).map(|it| it.id),
            ..Content::default()
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |view, cx| view.take_keyboard(window, cx));
    }

    fn lost_on_close(&self, _: &App) -> Option<SharedString> {
        None
    }

    fn render(&self, _: &mut Window, _: &mut App) -> AnyElement {
        self.clone().into_any_element()
    }

    fn footer(&self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        None
    }

    fn details(&self, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.update(cx, |view, cx| view.details(cx))
    }
}

impl Structure {
    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let size = match (&self.shown, self.search_box) {
            (Some(shown), SearchBox::Hidden) => shown.content.how_large.clone(),
            // There is no room for both.
            (Some(_), SearchBox::Shown) | (None, _) => None,
        };
        let quiet = || div().min_w_0().truncate().text_color(tokens.muted);
        div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .border_b_1()
            .border_color(tokens.line)
            .children(self.page_control(cx))
            .child(quiet().flex_1().children(size))
            .children(self.search_field(cx))
            .children(self.note().map(|note| quiet().child(note)))
            .children(self.copy_button(cx))
            .child(self.load_button(window, cx))
    }

    /// Only when there is something to choose between.
    fn page_control(&self, cx: &mut Context<Self>) -> Option<SegmentedControl<Page>> {
        let Listing { content, page, .. } = self.shown.as_ref()?;
        if content.pages.len() < 2 {
            return None;
        }
        let control = SegmentedControl::new("pages", *page);
        let control = content.pages.iter().fold(control, |control, page| {
            control.segment(*page, page.label())
        });
        Some(
            control.on_select(cx.listener(|view, page: &Page, window, cx| {
                view.turn_to(*page, (window, cx));
            })),
        )
    }

    fn search_field(&self, cx: &App) -> Option<Div> {
        let is_list = self.page().is_some_and(|page| !page.is_text());
        (is_list && self.search_box == SearchBox::Shown).then(|| {
            div()
                .flex_none()
                .key_context(key_context(&self.search.read(cx).value()))
                .child(search_box((&self.search, "Search this page"), cx))
        })
    }

    fn note(&self) -> Option<String> {
        if let Copying::Copied { .. } = self.copying {
            return Some("Copied".to_owned());
        }
        let shown = self.shown.as_ref()?;
        if let Some(waits_for) = self.visible_wait() {
            return Some(words_for(waits_for).to_owned());
        }
        match shown.page {
            Page::Schema => {
                let documents = shown.content.sampled()?;
                Some(format!("Based on {}", count(documents, "document")))
            }
            Page::Structure | Page::Indexes | Page::Definition | Page::Source => None,
        }
    }

    fn copy_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let availability = match self.copying {
            Copying::Asking { .. } => Availability::Unavailable,
            Copying::Nothing | Copying::Copied { .. } => Availability::Available,
        };
        self.can_copy(cx).then(|| {
            Button::new("Copy as SQL")
                .kind(ButtonKind::Quiet)
                .availability(availability)
                .on_click(cx.listener(|view, _, _, cx| view.copy_as_sql(cx)))
        })
    }

    fn can_copy(&self, cx: &App) -> bool {
        let known = self.known(cx);
        let language = known.map(|it| it.engine.descriptor().language);
        self.shown.is_some() && language == Some(Language::Sql)
    }

    fn load_button(&self, window: &Window, cx: &mut Context<Self>) -> Button {
        let (label, kind) = match self.page() {
            Some(Page::Schema) => ("Sample again", ButtonKind::Plain),
            Some(Page::Structure | Page::Indexes | Page::Definition | Page::Source) | None => {
                ("Refresh", ButtonKind::Quiet)
            }
        };
        let availability = match self.visible_wait().is_some() || self.known(cx).is_none() {
            true => Availability::Unavailable,
            false => Availability::Available,
        };
        with_shortcut(Button::new(label).kind(kind), &Refresh, window)
            .availability(availability)
            .on_click(cx.listener(|view, _, window, cx| view.load((window, cx))))
    }

    fn trouble(
        &self,
        (id, trouble): (&'static str, &Trouble),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Trouble {
            title,
            message,
            severity,
            remedy,
        } = trouble.clone();
        let state = ErrorState::new(title, message).severity(severity);
        let state = match remedy {
            Some(remedy) => {
                let button = Button::new(remedy.label());
                state.action(button.on_click(cx.listener(move |view, _, window, cx| {
                    view.put_right(&remedy, (window, cx));
                })))
            }
            None => state,
        };
        let place = div().id(id).flex_none().max_h(px(200.));
        place
            .overflow_y_scroll()
            .p(px(12.))
            .child(state)
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(shown) = &self.shown else {
            let words = self.visible_wait().map(words_for);
            return div()
                .p(px(16.))
                .text_color(cx.tokens().dim)
                .children(words)
                .into_any_element();
        };
        match shown.page {
            Page::Structure | Page::Schema | Page::Indexes => self.list(shown, cx),
            Page::Definition | Page::Source if shown.content.answer.source.is_none() => {
                EmptyState::new(
                    "Nothing to show",
                    "The server does not give the source of this.",
                )
                .into_any_element()
            }
            Page::Definition | Page::Source => Editor::new(&self.text)
                .readonly(true)
                .h(relative(1.))
                .appearance(false)
                .bordered(false)
                .line_height(px(22.))
                .gutter_style(line_numbers(cx.tokens()))
                .aria_label(shown.page.label())
                .into_any_element(),
        }
    }
}

fn words_for(waits_for: WaitsFor) -> &'static str {
    match waits_for {
        WaitsFor::Server => "Asking the server…",
        WaitsFor::Browser => "Finish signing in in your browser",
    }
}

impl Render for Structure {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_copy = self.can_copy(cx);
        let is_list = self.page().is_some_and(|page| !page.is_text());
        let troubles = [("trouble", &self.trouble), ("not-copied", &self.not_copied)];
        let troubles: Vec<_> = troubles
            .into_iter()
            .filter_map(|(id, trouble)| Some(self.trouble((id, trouble.as_ref()?), cx)))
            .collect();
        div()
            .on_action(cx.listener(|view, _: &SelectPrevious, _, cx| {
                view.step(Step::Previous, cx);
            }))
            .on_action(cx.listener(|view, _: &SelectNext, _, cx| view.step(Step::Next, cx)))
            .on_action(cx.listener(|view, _: &OpenSelected, _, cx| view.open_linked(cx)))
            .on_action(cx.listener(|view, _: &Leave, window, cx| view.stop_searching(window, cx)))
            .on_action(cx.listener(|view, _: &Find, window, cx| view.find(window, cx)))
            .on_action(cx.listener(|view, _: &Refresh, window, cx| view.load((window, cx))))
            .when(can_copy, |view| {
                view.on_action(cx.listener(|view, _: &CopyAsSql, _, cx| view.copy_as_sql(cx)))
            })
            .size_full()
            .flex()
            .flex_col()
            .child(self.toolbar(window, cx))
            .children(troubles)
            .child(
                // It has the keyboard before there is anything to show, so that shortcuts work.
                div()
                    .track_focus(&self.list)
                    .when(is_list, |body| body.key_context(LIST))
                    .flex_1()
                    .min_h_0()
                    .font_features(FontFeatures::disable_ligatures())
                    .child(self.body(cx)),
            )
    }
}
