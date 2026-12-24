use std::ops::Range;

use datawicket_ui::{ActiveTokens, EmptyState, Icon, IconName, Tokens, code_text};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, accesskit::Role, div,
    prelude::FluentBuilder, px, relative, uniform_list,
};
use gpui_component::tooltip::Tooltip;

use super::{
    Structure,
    content::{Fields, Page},
    facts::{Column, IndexFacts, Key, UseCount, never_used},
    listing::{Listing, Row, Section},
    schema::SchemaField,
    words::percent,
};

const ROW_HEIGHT: Pixels = px(32.);
const FIELD_ROW_HEIGHT: Pixels = px(34.);
const BAR_WIDTH: Pixels = px(72.);
const INDENT: f32 = 18.;
/// Deeper fields look like this, or no room would be left for their names.
const DEEPEST_INDENT: u16 = 6;
/// Shorter text fits in its cell, and a hint that repeats it would only be in the way.
const FITS: usize = 18;
/// How wide each cell is, as a share of its row.
const COLUMN_WIDTHS: [f32; 4] = [0.31, 0.25, 0.15, 0.29];
const INDEX_WIDTHS: [f32; 4] = [0.36, 0.36, 0.12, 0.16];
const FIELD_WIDTHS: [f32; 4] = [0.25, 0.27, 0.175, 0.305];

impl Structure {
    pub(super) fn list(&self, shown: &Listing, cx: &mut Context<Self>) -> AnyElement {
        let list = div()
            .id("list")
            .role(Role::ListBox)
            .aria_label(shown.page.label())
            .size_full()
            .flex()
            .flex_col();
        if shown.rows.is_empty() {
            return list.child(nothing(shown)).into_any_element();
        }
        let header = match shown.page {
            Page::Schema => Some(header(
                (["Field", "Type", "Present in", "Examples"], FIELD_WIDTHS),
                cx.tokens(),
            )),
            Page::Indexes => Some(index_header(cx.tokens())),
            Page::Structure | Page::Definition | Page::Source => None,
        };
        let rows = cx.processor(|view, range: Range<usize>, _: &mut Window, cx| {
            let selected = view.shown.as_ref().and_then(Listing::selected);
            let rows = range.filter_map(|position| view.row((position, selected), cx));
            rows.collect::<Vec<_>>()
        });
        let rows = uniform_list("rows", shown.rows.len(), rows)
            .track_scroll(&self.scroll)
            .size_full();
        list.when(shown.page == Page::Structure, |list| list.pt(px(8.)))
            .children(header)
            .child(div().flex_1().min_h_0().child(rows))
            .into_any_element()
    }

    fn row(
        &self,
        (position, selected): (usize, Option<Row>),
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self.shown.as_ref()?;
        let tokens = cx.tokens();
        let row = *shown.rows.get(position)?;
        let line = match row {
            Row::Title(section) => section_title(section),
            Row::Header(Section::Columns) => {
                let names = ["Column", "Type", "Nullable", "Default"];
                header((names, COLUMN_WIDTHS), tokens).pl(px(40.))
            }
            Row::Header(Section::Indexes) => index_header(tokens),
            Row::Nothing(section) => nothing_in(section, shown).text_color(tokens.dim),
            Row::Space => div().h(ROW_HEIGHT),
            Row::Field(at) => match &shown.content.fields {
                Fields::Declared(columns) => column_line(columns.get(at)?, tokens),
                Fields::Sampled(fields) => field_line(fields.get(at)?, tokens),
            },
            Row::Index(at) => index_line(shown.content.indexes().get(at)?, tokens),
        };
        if !row.can_be_selected() {
            return Some(line.into_any_element());
        }
        let is_selected = selected == Some(row);
        Some(
            line.id(position)
                .role(Role::ListBoxOption)
                .aria_selected(is_selected)
                .map(|line| match is_selected {
                    true => line.bg(tokens.selected),
                    false => line.hover(|style| style.bg(tokens.hover)),
                })
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.list.focus(window, cx);
                    view.select(row, cx);
                }))
                .into_any_element(),
        )
    }
}

fn nothing(shown: &Listing) -> EmptyState {
    match (shown.is_searched(), shown.page) {
        (true, _) => EmptyState::new("Nothing found", "Try other words."),
        (false, Page::Schema) => EmptyState::new(
            "No documents yet",
            "The fields of this collection come from the documents in it.",
        ),
        (false, _) if shown.content.indexes.is_none() => EmptyState::new(
            "The indexes are not known",
            "The server did not list them. Your user may not have the right to see them.",
        ),
        (false, _) => EmptyState::new("No indexes", "Nothing is indexed here."),
    }
}

fn nothing_in(section: Section, shown: &Listing) -> Div {
    let words = match (shown.is_searched(), section) {
        (true, _) => "Nothing found",
        (false, Section::Columns) => "No columns",
        (false, Section::Indexes) => "No indexes",
    };
    div().h(ROW_HEIGHT).px(px(16.)).child(words)
}

pub fn section_title(section: Section) -> Div {
    let words = match section {
        Section::Columns => "Columns",
        Section::Indexes => "Indexes",
    };
    div()
        .h(ROW_HEIGHT)
        .px(px(16.))
        .flex()
        .items_center()
        .font_weight(FontWeight::SEMIBOLD)
        .child(words)
}

fn line(height: Pixels, tokens: &Tokens) -> Div {
    div()
        .w_full()
        .h(height)
        .flex_none()
        .px(px(16.))
        .flex()
        .items_center()
        .border_b_1()
        .border_color(tokens.line)
}

fn header((names, widths): ([&'static str; 4], [f32; 4]), tokens: &Tokens) -> Div {
    let cells = names.into_iter().zip(widths);
    line(ROW_HEIGHT, tokens)
        .text_size(px(12.))
        .text_color(tokens.dim)
        .children(cells.map(|(name, width)| cell(width).child(name)))
}

fn index_header(tokens: &Tokens) -> Div {
    header(
        (["Index", "Definition", "Size", "Scans"], INDEX_WIDTHS),
        tokens,
    )
}

fn cell(width: f32) -> Div {
    div()
        .w(relative(width))
        .flex_none()
        .min_w_0()
        .pr(px(12.))
        .truncate()
}

/// Code in a cell. All of it shows on hover when it may be cut off.
fn code((id, width): (&'static str, f32), text: &SharedString) -> Stateful<Div> {
    let place = cell(width).child(code_text(text.clone()).truncate());
    let full = (text.len() > FITS).then(|| text.clone());
    with_hint(place.id(id), full)
}

fn with_hint(element: Stateful<Div>, hint: Option<SharedString>) -> Stateful<Div> {
    element.when_some(hint, |element, hint| {
        element.tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
    })
}

fn column_line(column: &Column, tokens: &Tokens) -> Div {
    let [name, type_name, nullable, default] = COLUMN_WIDTHS;
    let icon = column.key.map(|key| match key {
        Key::Primary => IconName::Key,
        Key::Foreign => IconName::Link,
    });
    let hint = match (&column.note, column.name.len() > FITS) {
        (Some(note), _) => Some(format!("{}\n{note}", column.name).into()),
        (None, true) => Some(column.name.clone()),
        (None, false) => None,
    };
    let name = cell(name).child(code_text(column.name.clone()).truncate());
    line(ROW_HEIGHT, tokens)
        .child(
            div()
                .w(px(24.))
                .flex_none()
                .text_color(tokens.dim)
                .children(icon.map(|icon| Icon::from(icon).size(px(12.)))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .text_color(tokens.muted)
                .child(with_hint(name.id("name"), hint).text_color(tokens.text))
                .child(code(("type", type_name), &column.type_name))
                .child(cell(nullable).child(column.nullable))
                .child(code(("default", default), &column.default)),
        )
}

fn index_line(index: &IndexFacts, tokens: &Tokens) -> Div {
    let [name, definition, size, scans] = INDEX_WIDTHS;
    line(ROW_HEIGHT, tokens)
        .text_color(tokens.muted)
        .child(code(("name", name), &index.name).text_color(tokens.text))
        .child(code(("definition", definition), &index.definition))
        .child(cell(size).children(index.size.clone()))
        .child(match &index.use_count {
            None => cell(scans).id("scans"),
            Some(UseCount::Times(count)) => cell(scans).id("scans").child(count.clone()),
            Some(UseCount::Never(since)) => {
                let place = cell(scans).id("scans").text_color(tokens.amber);
                with_hint(place.child("Never used"), Some(never_used(*since)))
            }
        })
}

fn field_line(field: &SchemaField, tokens: &Tokens) -> Div {
    let [name, types, presence, examples] = FIELD_WIDTHS;
    let depth = u16::try_from(field.depth()).map_or(DEEPEST_INDENT, |it| it.min(DEEPEST_INDENT));
    let types_color = match field.warning {
        Some(_) => tokens.amber,
        None => tokens.muted,
    };
    line(FIELD_ROW_HEIGHT, tokens)
        .child(
            code(("name", name), &field.name)
                .pl(px(INDENT * f32::from(depth)))
                .text_color(tokens.text),
        )
        .child(code(("types", types), &field.types).text_color(types_color))
        .child(cell(presence).child(presence_bar(field.presence, tokens)))
        .child(code(("examples", examples), &field.examples).text_color(tokens.dim))
}

fn presence_bar(presence: f64, tokens: &Tokens) -> Div {
    let bar = || div().h(px(4.)).rounded(px(2.));
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            bar().w(BAR_WIDTH).flex_none().bg(tokens.strong_line).child(
                bar()
                    .w(Pixels::from(presence * f64::from(BAR_WIDTH)))
                    .bg(tokens.muted),
            ),
        )
        .child(div().text_color(tokens.muted).child(percent(presence)))
}
