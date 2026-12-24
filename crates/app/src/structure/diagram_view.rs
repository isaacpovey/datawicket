use datawicket_ui::{CONTROL_RADIUS, FocusRing, Tokens, code_text};
use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, accesskit::Role, div, px,
    relative,
};
use gpui_component::tooltip::Tooltip;

use super::{
    Structure,
    diagram::{BOX_WIDTH, Diagram, HEADER_HEIGHT, Line, ROW_HEIGHT, TableBox},
};

/// The lines first, so that a box covers where they end.
pub fn drawn(diagram: &Diagram, (tokens, cx): (&Tokens, &Context<Structure>)) -> Div {
    let lines = diagram
        .lines
        .iter()
        .flat_map(|line| drawn_line(line, tokens));
    let boxes = diagram.boxes.iter().enumerate();
    let boxes = boxes.map(|(position, table)| match position {
        0 => drawn_box((position, table), tokens)
            .border_color(tokens.accent)
            .into_any_element(),
        _ => {
            let object = table.object.clone();
            let open = cx.listener(move |view, _, _, cx| view.open(object.clone(), cx));
            linked_box(drawn_box((position, table), tokens), (table, tokens), open)
        }
    });
    div()
        .relative()
        .w_full()
        .h(diagram.height)
        .children(lines)
        .children(boxes)
}

fn linked_box(
    drawn: Stateful<Div>,
    (table, tokens): (&TableBox, &Tokens),
    open: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let name = table.name.clone();
    drawn
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Open {name}")))
        .focus_ring(tokens)
        .hover(|style| style.border_color(tokens.dim))
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
        .on_click(open)
        .into_any_element()
}

fn drawn_box((position, table): (usize, &TableBox), tokens: &Tokens) -> Stateful<Div> {
    div()
        .id(position)
        .absolute()
        .top(table.top)
        .left(relative(table.side.start()))
        .w(relative(BOX_WIDTH))
        .h(table.height())
        .overflow_hidden()
        .rounded(CONTROL_RADIUS)
        .border_1()
        .border_color(tokens.strong_line)
        .bg(tokens.background)
        .child(
            div()
                .h(HEADER_HEIGHT)
                .px(px(10.))
                .flex()
                .items_center()
                .bg(tokens.raised)
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .child(div().truncate().child(table.name.clone())),
        )
        .children(table.keys.iter().map(|key| {
            div()
                .h(ROW_HEIGHT)
                .px(px(10.))
                .flex()
                .items_center()
                .text_color(tokens.muted)
                .child(code_text(key.shown.clone()).text_size(px(11.5)).truncate())
        }))
}

/// Across to its lane, along that, and across to the other key.
fn drawn_line(line: &Line, tokens: &Tokens) -> [Div; 3] {
    let part = || div().absolute().bg(tokens.dim);
    let across = |edge: f32| {
        part()
            .left(relative(edge.min(line.lane)))
            .w(relative((edge - line.lane).abs()))
            .h(px(1.))
    };
    let top = line.from.y.min(line.to.y);
    [
        across(line.from.side.edge()).top(line.from.y),
        part()
            .left(relative(line.lane))
            .w(px(1.))
            .top(top)
            .h((line.from.y - line.to.y).abs() + px(1.)),
        across(line.to.side.edge()).top(line.to.y),
    ]
}
