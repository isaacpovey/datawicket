//! Sorting, filtering, counting, and going where a value leads.

use datawicket_core::{
    browse::{Condition, FilterRequest, Sort, Test},
    engine::Returns,
};
use gpui::{App, Context, WeakEntity};
use gpui_component::{
    WindowExt,
    menu::{PopupMenu, PopupMenuItem},
};
use std::rc::Rc;

use super::{
    DataEvent, DataView, InWindow, Whereabouts,
    ask::{AskError, Question},
    keys::{CopyRow, DeleteRows, EditAsText, FilterByValue, LeaveOutValue, OpenLinkedRow, SetNull},
    linked::link_at,
    paging::Total,
    reading::in_words,
    sort::{can_be_named, slow_to_sort, turned},
    spot::{names, value_in},
};
use crate::{
    actions::EditCell,
    console::short_count,
    grid::{MoreInMenu, is_no_value, one_line},
    structure::Trouble,
    tree::is_understood_in_path,
};

impl DataView {
    pub(super) fn sort_by_column(&mut self, column: usize, (window, cx): InWindow<'_, '_>) {
        let shown = self.shown.as_ref();
        let columns = shown.and_then(|shown| shown.sheet.columns(cx));
        let name = columns.and_then(|columns| Some(columns.get(column)?.name.clone()));
        if let Some(name) = name {
            self.turn_sort(vec![name], (window, cx));
        }
    }

    pub(super) fn turn_sort(&mut self, path: Vec<String>, (window, cx): InWindow<'_, '_>) {
        self.sort_by(turned(self.wanted.sort.as_ref(), path), (window, cx));
    }

    /// Asks first when the server would have to sort very many rows itself.
    pub(super) fn sort_by(&mut self, sort: Option<Sort>, (window, cx): InWindow<'_, '_>) {
        let question = Question {
            sort,
            filter: self.wanted.filter.clone(),
        };
        let (detail, sort) = (self.detail(), &question.sort);
        let slow = detail.zip(sort.as_ref()).and_then(|(detail, sort)| {
            Some((slow_to_sort(detail, &sort.path)?, sort.path.join(".")))
        });
        let Some((rows, name)) = slow else {
            return self.look_at(question, (window, cx));
        };
        let view = cx.entity();
        let words = format!(
            "About {} {}s would be sorted, and no index has them in this order. That can take \
             long, and slows the server down for others.",
            short_count(rows),
            self.thing(),
        );
        let name = one_line(&name);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, question) = (view.clone(), question.clone());
            alert
                .title(format!("Sort by {name}?"))
                .description(words.clone())
                .show_cancel(true)
                .ok_text("Sort anyway")
                .on_ok(move |_, window, cx| {
                    let question = question.clone();
                    view.update(cx, |view, cx| view.look_at(question, (window, cx)));
                    true
                })
        });
    }

    /// What a query can sort by, by the names in the server's own words.
    pub(super) fn sortable(&self) -> Vec<Vec<String>> {
        let fields = self.detail().map(|detail| detail.fields.as_slice());
        let fields = fields.unwrap_or_default().iter();
        let named = fields.filter(|field| can_be_named(field));
        named.map(|field| field.path.clone()).collect()
    }

    /// Only the rows that meet these.
    pub fn look_for(&mut self, conditions: Vec<Condition>, (window, cx): InWindow<'_, '_>) {
        let request = FilterRequest {
            within: None,
            conditions,
        };
        self.filter_with(request, (window, cx));
    }

    fn filter_with(&mut self, request: FilterRequest, (window, cx): InWindow<'_, '_>) {
        let filter = self.services.bridge.run(self.place().filter(request));
        self.asking = Some(cx.spawn_in(window, async move |view, cx| {
            let filter = filter.await.unwrap_or(Err(AskError::NoAnswer));
            // The tab may be closed by now.
            view.update_in(cx, |view, window, cx| match filter {
                Ok(filter) => {
                    view.filter.show(&filter, (window, cx));
                    let question = Question {
                        filter: Some(filter),
                        sort: view.wanted.sort.clone(),
                    };
                    view.look_at(question, (window, cx));
                }
                Err(error) => {
                    view.trouble = Some(Trouble::of("No filter could be made of this", &error));
                    cx.notify();
                }
            })
            .unwrap_or(());
        }));
    }

    /// `None` where a query cannot name the field, or there is no value.
    pub(super) fn condition(
        &self,
        test: fn(datawicket_core::value::Value) -> Test,
        cx: &App,
    ) -> Option<Condition> {
        let sheet = &self.shown.as_ref()?.sheet;
        let spot = sheet.selected(cx)?;
        let row = sheet.values(spot.row, cx)?;
        let path = match sheet.columns(cx) {
            Some(columns) => vec![columns.get(*spot.path.first()?)?.name.clone()],
            None => {
                let names = names(row.first()?, spot.path.get(1..)?);
                let is_named =
                    !names.is_empty() && names.iter().all(|it| is_understood_in_path(it));
                is_named.then_some(names)?
            }
        };
        let value = value_in(row, &spot.path).filter(|value| !is_no_value(value))?;
        let test = test(value.clone());
        Some(Condition { path, test })
    }

    pub(super) fn filter_by_value(
        &mut self,
        test: fn(datawicket_core::value::Value) -> Test,
        (window, cx): InWindow<'_, '_>,
    ) {
        let Some(condition) = self.condition(test, cx) else {
            return self.say("No filter can name this field.", cx);
        };
        let request = FilterRequest {
            // The value is from these rows, and others may be on their way.
            within: self
                .shown
                .as_ref()
                .and_then(|it| it.question.filter.clone()),
            conditions: vec![condition],
        };
        self.filter_with(request, (window, cx));
    }

    pub(super) fn count_exactly(&mut self, cx: &mut Context<Self>) {
        if self.whereabouts == Whereabouts::Moved {
            return;
        }
        let place = self.place();
        let Some(shown) = &mut self.shown else {
            return;
        };
        let count = place.count(shown.question.filter.clone());
        let count = self.services.bridge.run(count);
        shown.counting = Some(cx.spawn(async move |view, cx| {
            let count = count.await.unwrap_or(Err(AskError::NoAnswer));
            // The tab may be closed by now.
            view.update(cx, |view, cx| view.finish_counting(count, cx))
                .unwrap_or(());
        }));
        cx.notify();
    }

    /// Only comes while the rows it is about are on screen.
    fn finish_counting(&mut self, count: Result<u64, AskError>, cx: &mut Context<Self>) {
        cx.notify();
        let Some(shown) = &mut self.shown else {
            return;
        };
        shown.counting = None;
        match count {
            Ok(count) => shown.total = Total::Exactly(count),
            Err(error) => {
                let next = "Try Count exactly again, or filter to have fewer to count.";
                self.say(in_words("They could not be counted", (&error, next)), cx);
            }
        }
    }

    /// What is known without counting.
    pub(super) fn estimate(&self, question: &Question) -> Total {
        let rows = self.detail().and_then(|detail| detail.estimated_rows);
        match (&question.filter, rows) {
            (None, Some(rows)) => Total::About(rows),
            (Some(_), _) | (None, None) => Total::Unknown,
        }
    }

    /// Rows may have come or gone since they were counted.
    pub(super) fn estimate_again(&mut self) {
        let question = self.shown.as_ref().map(|shown| shown.question.clone());
        let total = question.map(|question| self.estimate(&question));
        if let Some((shown, total)) = self.shown.as_mut().zip(total) {
            (shown.total, shown.counting) = (total, None);
        }
    }

    /// The row that the selected value points to, in its own table.
    pub(super) fn open_linked(&mut self, cx: &mut Context<Self>) {
        let target = self.linked_to(cx);
        match target {
            Some((object, conditions)) => cx.emit(DataEvent::OpenRows(object, conditions)),
            None => self.say("This value leads nowhere.", cx),
        }
    }

    fn linked_to(&self, cx: &App) -> Option<(datawicket_core::catalog::ObjectRef, Vec<Condition>)> {
        let sheet = &self.shown.as_ref()?.sheet;
        let spot = sheet.selected(cx)?;
        let row = sheet.values(spot.row, cx)?;
        let path = match sheet.columns(cx) {
            Some(columns) => vec![columns.get(*spot.path.first()?)?.name.clone()],
            None => names(row.first()?, spot.path.get(1..)?),
        };
        link_at(self.detail()?, (&path, row, sheet.columns(cx)))
    }

    pub(super) fn open_as_query(&mut self, (window, cx): InWindow<'_, '_>) {
        // Others may be on their way, or have failed.
        let question = match &self.shown {
            Some(shown) => Question {
                filter: shown.question.filter.clone(),
                sort: shown
                    .question
                    .sort
                    .as_ref()
                    .or(shown.order_at_first.as_ref())
                    .cloned(),
            },
            None => self.wanted.clone(),
        };
        let source = self.place().source(question);
        let source = self.services.bridge.run(source);
        self.asking = Some(cx.spawn_in(window, async move |view, cx| {
            let source = source.await.unwrap_or(Err(AskError::NoAnswer));
            // The tab may be closed by now.
            view.update(cx, |view, cx| match source {
                Ok(source) => cx.emit(DataEvent::OpenQuery(source)),
                Err(error) => {
                    view.trouble = Some(Trouble::of("No query could be made of this", &error));
                    cx.notify();
                }
            })
            .unwrap_or(());
        }));
    }
}

/// What the cells offer besides copying.
pub fn menu(view: WeakEntity<DataView>) -> MoreInMenu {
    Rc::new(move |menu: PopupMenu, cx: &App| {
        let Some(view) = view.upgrade() else {
            return menu;
        };
        let view = view.read(cx);
        let can_filter = view.condition(Test::Is, cx).is_some();
        let can_edit = view.can_edit().is_ok();
        let leads = view.linked_to(cx).is_some();
        let is_document = view.returns == Returns::Documents;
        let act = |label: &'static str, action| PopupMenuItem::new(label).action(action);
        let menu = menu
            .separator()
            .item(act("Filter by this value", Box::new(FilterByValue)).disabled(!can_filter))
            .item(act("Leave out this value", Box::new(LeaveOutValue)).disabled(!can_filter))
            .item(act("Open linked row", Box::new(OpenLinkedRow)).disabled(!leads))
            .separator()
            .item(act("Edit", Box::new(EditCell)).disabled(!can_edit));
        let menu = match is_document {
            true => menu.item(act("Edit as text", Box::new(EditAsText)).disabled(!can_edit)),
            false => menu,
        };
        let (copy, delete) = match is_document {
            true => ("Copy as a new document", "Delete document"),
            false => ("Copy as a new row", "Delete rows"),
        };
        menu.item(act("Set to null", Box::new(SetNull)).disabled(!can_edit))
            .item(act(copy, Box::new(CopyRow)).disabled(!can_edit))
            .item(
                act(delete, Box::new(DeleteRows))
                    .danger()
                    .disabled(!can_edit),
            )
    })
}
