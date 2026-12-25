//! What stands beside the list, in the details panel of the window.

use datawicket_core::{browse::Test, catalog::ObjectRef};
use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, EmptyState, KeyValueList, Tokens, code_text,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledText, Window, div, list,
    prelude::FluentBuilder, px,
};

use gpui_component::ActiveTheme;

use super::{
    ShowRows, Structure,
    content::{ConstraintFacts, Fields, Page},
    diagram_view::drawn,
    facts::{IndexFacts, UseCount, never_used},
    listing::{Listing, Row},
    schema::{SchemaField, Warning},
};

/// The diagram, and below it a title with a row for each constraint.
pub fn rows(constraints: usize) -> usize {
    match constraints {
        0 => 1,
        some => 2 + some,
    }
}

impl Structure {
    pub fn details(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.shown.as_ref()?;
        match shown.page {
            Page::Structure => Some(self.relations(cx)),
            Page::Schema => self.field_details(shown, cx),
            Page::Indexes => {
                let Row::Index(at) = shown.selected()? else {
                    return None;
                };
                Some(index_details(shown.content.indexes().get(at)?))
            }
            Page::Definition | Page::Source => {
                Some(EmptyState::new("No details", "All of it is on the page.").into_any_element())
            }
        }
    }

    fn relations(&self, cx: &mut Context<Self>) -> AnyElement {
        let row = cx.processor(|view, position: usize, _: &mut Window, cx| {
            let row = view.panel_row(position, cx);
            div().children(row).into_any_element()
        });
        list(self.panel.clone(), row).size_full().into_any_element()
    }

    fn panel_row(&self, position: usize, cx: &Context<Self>) -> Option<Div> {
        let shown = self.shown.as_ref()?;
        let tokens = cx.tokens();
        match position {
            0 => Some(diagram_row(shown, (tokens, cx))),
            1 => Some(section(tokens).pb(px(0.)).child(title("Other constraints"))),
            _ => {
                let at = *shown.constraints.get(position - 2)?;
                Some(constraint(shown.content.constraints.get(at)?, tokens))
            }
        }
    }

    fn field_details(&self, shown: &Listing, cx: &Context<Self>) -> Option<AnyElement> {
        let (Row::Field(at), Fields::Sampled(fields)) = (shown.selected()?, &shown.content.fields)
        else {
            return None;
        };
        let (field, tokens) = (fields.get(at)?, cx.tokens());
        let linked = field.points_to.as_ref().map(|to| self.link(to, cx));
        let warned = field.warning.as_ref();
        let warned = warned.map(|it| warning(it, (tokens, cx.theme().mono_font_family.clone())));
        let indexes = shown.content.indexes();
        let no_index = match shown.content.indexes {
            Some(_) => "None",
            None => "Not known",
        };
        Some(
            div()
                .id("field-details")
                .size_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .p(px(16.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(code_text(field.full_name.clone()).font_weight(FontWeight::SEMIBOLD))
                        .children(warned)
                        .children(find_button(field, cx)),
                )
                .child(
                    div()
                        .pt(px(12.))
                        .border_t_1()
                        .border_color(tokens.line)
                        .child(facts_about(field, linked)),
                )
                .child(
                    section(tokens)
                        .child(title(format!("Indexes on {}", self.name())))
                        .children(indexes.iter().map(|index| {
                            code_text(index.name.clone())
                                .text_color(tokens.muted)
                                .truncate()
                        }))
                        .when(indexes.is_empty(), |section| {
                            section.child(div().text_color(tokens.dim).child(no_index))
                        }),
                )
                .into_any_element(),
        )
    }

    fn link(&self, to: &ObjectRef, cx: &Context<Self>) -> Button {
        let object = to.clone();
        Button::new(super::words::line(
            to.path.last().map_or("", String::as_str),
        ))
        .kind(ButtonKind::Plain)
        .on_click(cx.listener(move |view, _, _, cx| view.open(object.clone(), cx)))
    }
}

/// Shows the documents that the warning is about.
fn find_button(field: &SchemaField, cx: &Context<Structure>) -> Option<Div> {
    let missed = field.warning.as_ref()?.missed.clone()?;
    let find = Button::new(find_label(&missed.test)).on_click(cx.listener(move |_, _, _, cx| {
        cx.emit(ShowRows(vec![missed.clone()]));
    }));
    Some(div().flex().pt(px(6.)).child(find))
}

/// Names a type only when nothing else is found.
fn find_label(test: &Test) -> &'static str {
    let is_text = |name: &String| matches!(name.as_str(), "string" | "symbol");
    match test {
        Test::HasType(types) if types.iter().all(is_text) => "Find the string values",
        Test::HasType(_) | Test::Is(_) | Test::IsNot(_) => "Find these values",
    }
}

/// Below a line across the panel.
fn section(tokens: &Tokens) -> Div {
    div()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .border_t_1()
        .border_color(tokens.line)
}

fn title(words: impl Into<SharedString>) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .truncate()
        .child(words.into())
}

fn diagram_row(shown: &Listing, (tokens, cx): (&Tokens, &Context<Structure>)) -> Div {
    let row = div()
        .p(px(16.))
        .pb(px(24.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(title("Relations"));
    let Some(diagram) = &shown.diagram else {
        let words = match shown.is_searched() {
            true => "Nothing found",
            false => "No table is linked to this one.",
        };
        return row.child(div().text_color(tokens.dim).child(words));
    };
    row.child(drawn(diagram, (tokens, cx)))
        .children((diagram.left_out > 0).then(|| {
            let words = format!("and {} more", diagram.left_out);
            div().text_color(tokens.dim).child(words)
        }))
}

fn constraint(constraint: &ConstraintFacts, tokens: &Tokens) -> Div {
    div()
        .px(px(16.))
        .pt(px(8.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(code_text(constraint.name.clone()).text_color(tokens.muted))
        .child(code_text(constraint.definition.clone()).text_color(tokens.dim))
}

fn facts_about(field: &SchemaField, linked: Option<Button>) -> KeyValueList {
    let range = [("Smallest", &field.smallest), ("Largest", &field.largest)];
    let range = range
        .into_iter()
        .filter_map(|(name, value)| Some((name, value.clone()?)));
    let list = range.fold(KeyValueList::default(), |list, (name, value)| {
        list.row(name, code_text(value).min_w_0())
    });
    let list = list.row("Indexed", div().min_w_0().child(field.coverage.words()));
    match linked {
        Some(link) => list.row("Points to", link),
        None => list,
    }
}

fn index_details(index: &IndexFacts) -> AnyElement {
    let definition = code_text(index.definition.clone()).min_w_0();
    let list = KeyValueList::default().row("Definition", definition);
    let list = match &index.size {
        Some(size) => list.row("Size", size.clone()),
        None => list,
    };
    let list = match &index.use_count {
        Some(UseCount::Times(count)) => list.row("Scans", count.clone()),
        Some(UseCount::Never(since)) => {
            list.row("Scans", div().min_w_0().child(never_used(*since)))
        }
        None => list,
    };
    div()
        .id("index-details")
        .size_full()
        .overflow_y_scroll()
        .child(
            code_text(index.name.clone())
                .p(px(16.))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(list)
        .into_any_element()
}

fn warning(warning: &Warning, (tokens, code_font): (&Tokens, SharedString)) -> Div {
    let title = format!("{}. ", warning.title);
    let condition = &warning.condition;
    let condition = title.len() + condition.start..title.len() + condition.end;
    let text = StyledText::new(format!("{title}{}", warning.message))
        .with_highlights([
            (0..title.len(), tokens.amber.into()),
            // Another font needs a run of its own.
            (condition.clone(), HighlightStyle::default()),
        ])
        .with_font_family_overrides([(condition, code_font)]);
    div()
        .text_color(tokens.muted)
        .line_height(px(20.))
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_names_what_it_finds() {
        for (types, expected) in [
            (&["string", "symbol"][..], "Find the string values"),
            (&["string", "symbol", "bool"], "Find these values"),
            (&["bool"], "Find these values"),
        ] {
            let types = types.iter().map(|it| (*it).to_owned()).collect();
            assert_eq!(find_label(&Test::HasType(types)), expected);
        }
    }
}
