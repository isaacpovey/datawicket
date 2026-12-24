use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, EmptyState, ErrorState, IconName, SegmentedControl,
};
use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::menu::DropdownMenu;

use super::{Console, Page, Shown, export::Subject, result_view::export_item, words::grouped};
use crate::{
    grid::{Csv, RowFormat},
    playground::{Documents, ExtendedJson, Layout, Named, Script},
};

type Written = (&'static dyn RowFormat, Subject);

impl Console {
    fn named(&self) -> Option<&Named> {
        let shown = self.shown.as_ref()?;
        match shown.page {
            Page::Value(position) => shown.script.as_ref()?.named.get(position),
            Page::Statement(_) | Page::Notices | Page::Errors => None,
        }
    }

    /// The value of a script that is on screen.
    pub(super) fn documents(&self) -> Option<&Entity<Documents>> {
        Some(&self.named()?.documents)
    }

    pub(super) fn document_controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let exports = self.exports()?;
        let layouts = SegmentedControl::new("documents-as", self.documents_as)
            .segment(Layout::Tree, "Tree")
            .segment(Layout::Table, "Table")
            .segment(Layout::Json, "JSON")
            .on_select(cx.listener(|console, layout: &Layout, _, cx| {
                console.show_documents_as(*layout, cx);
            }));
        let controls = div().flex_none().flex().items_center().gap(px(8.));
        Some(controls.child(layouts).child(export_button(exports, cx)))
    }

    /// Of the value that is on screen.
    pub(super) fn exports(&self) -> Option<[Written; 2]> {
        let name = &self.named()?.name;
        Some([
            (&ExtendedJson, Subject::Documents(name.clone())),
            (&Csv, Subject::Fields(name.clone())),
        ])
    }

    pub(super) fn show_documents_as(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.documents_as = layout;
        let script = self.shown.as_ref().and_then(|shown| shown.script.as_ref());
        for named in script.into_iter().flat_map(|script| &script.named) {
            named
                .documents
                .update(cx, |documents, cx| documents.show_as(layout, cx));
        }
        cx.notify();
    }

    /// What the script asked of the database, beside whatever it left.
    pub(super) fn operations(&self, cx: &Context<Self>) -> Option<Div> {
        let panel = &self.shown.as_ref()?.script.as_ref()?.panel;
        (!panel.read(cx).is_empty()).then(|| {
            div()
                .w(px(360.))
                .flex_none()
                .h_full()
                .border_l_1()
                .border_color(cx.tokens().line)
                .child(panel.clone())
        })
    }
}

fn export_button(exports: [Written; 2], cx: &Context<Console>) -> impl IntoElement + use<> {
    let console = cx.weak_entity();
    Button::new("Export")
        .icon(IconName::ArrowUpRight)
        .kind(ButtonKind::Quiet)
        .dropdown_menu(move |menu, _, _| {
            exports.iter().cloned().fold(menu, |menu, written| {
                menu.item(export_item(written, console.clone()))
            })
        })
}

impl Shown {
    pub(super) fn script_tabs(&self, script: &Script) -> Option<SegmentedControl<Page>> {
        let tabs = SegmentedControl::new("pages", self.page);
        let tabs = script
            .named
            .iter()
            .enumerate()
            .fold(tabs, |tabs, (position, named)| {
                tabs.segment(Page::Value(position), label(named))
            });
        let prints = u64::try_from(self.results.notice_count).unwrap_or(u64::MAX);
        let tabs = match prints {
            0 => tabs,
            prints => tabs.segment(Page::Notices, format!("Output {}", grouped(prints))),
        };
        let tabs = match self.failure {
            Some(_) => tabs.segment(Page::Errors, "Errors"),
            None => tabs,
        };
        let has_tabs = !script.named.is_empty() || prints > 0 || self.failure.is_some();
        has_tabs.then_some(tabs)
    }

    pub(super) fn script_page(&self) -> Option<AnyElement> {
        if self.page == Page::Errors {
            let failure = self.failure.clone()?;
            let error = ErrorState::new(failure.title, failure.message).severity(failure.severity);
            let page = div().id("errors").size_full().overflow_y_scroll();
            return Some(page.p(px(12.)).child(error).into_any_element());
        }
        let Page::Value(position) = self.page else {
            return None;
        };
        match self.script.as_ref()?.named.get(position) {
            Some(named) => Some(named.documents.clone().into_any_element()),
            None => self
                .finished
                .map(|_| EmptyState::new("Done", "The script left no values.").into_any_element()),
        }
    }
}

fn label(named: &Named) -> String {
    match named.count {
        Some(count) => format!("{} {}", named.name.label, grouped(count)),
        None => named.name.label.clone(),
    }
}
