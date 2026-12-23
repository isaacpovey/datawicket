use std::rc::Rc;

use datawicket_access::Effect;
use gpui::{
    App, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window,
    accesskit::{Role, Toggled},
    div,
    prelude::FluentBuilder,
    px,
};

use super::Tone;
use crate::{
    focus::FocusRing,
    tokens::{ActiveTokens, Tokens},
};

type SelectHandler<T> = Rc<dyn Fn(&T, &mut Window, &mut App)>;

struct Segment<T> {
    value: T,
    label: SharedString,
    /// Colour when selected. Plain when there is none.
    tone: Option<Tone>,
}

impl<T> Segment<T> {
    /// Text colour and fill when selected.
    fn selected_colors(&self, tokens: &Tokens) -> (Hsla, Hsla) {
        self.tone
            .map_or((tokens.text, tokens.selected), |tone| tone.colors(tokens))
    }
}

/// One choice out of a few, all visible at once.
#[derive(IntoElement)]
pub struct SegmentedControl<T: PartialEq + 'static> {
    id: ElementId,
    selected: T,
    segments: Vec<Segment<T>>,
    /// Every segment this wide, or as wide as its own label.
    segment_width: Option<Pixels>,
    on_select: Option<SelectHandler<T>>,
}

impl<T: PartialEq + 'static> SegmentedControl<T> {
    pub fn new(id: impl Into<ElementId>, selected: T) -> Self {
        Self {
            id: id.into(),
            selected,
            segments: Vec::new(),
            segment_width: None,
            on_select: None,
        }
    }

    pub fn segment(mut self, value: T, label: impl Into<SharedString>) -> Self {
        self.segments.push(Segment {
            value,
            label: label.into(),
            tone: None,
        });
        self
    }

    pub fn on_select(self, handler: impl Fn(&T, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_select: Some(Rc::new(handler)),
            ..self
        }
    }
}

impl<T: PartialEq + 'static> RenderOnce for SegmentedControl<T> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let Self {
            id,
            selected,
            segments,
            segment_width,
            on_select,
        } = self;
        let buttons = segments.into_iter().enumerate().map(|(index, segment)| {
            let is_selected = segment.value == selected;
            let (color, fill) = segment.selected_colors(tokens);
            div()
                .id(index)
                .role(Role::RadioButton)
                .aria_label(segment.label.clone())
                .aria_toggled(Toggled::from(is_selected))
                .h(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .map(|button| match segment_width {
                    Some(width) => button.w(width),
                    None => button.px(px(10.)),
                })
                .when(is_selected, |button| button.bg(fill).text_color(color))
                .focus_ring(tokens)
                .child(segment.label)
                .when_some(on_select.clone(), |button, on_select| {
                    button.on_click(move |_, window, cx| on_select(&segment.value, window, cx))
                })
        });
        div()
            .id(id)
            .role(Role::RadioGroup)
            .flex()
            .flex_none()
            .gap(px(1.))
            .p(px(2.))
            .border_1()
            .border_color(tokens.strong_line)
            .rounded(px(7.))
            .text_size(px(12.))
            .text_color(segment_width.map_or(tokens.muted, |_| tokens.dim))
            .children(buttons)
    }
}

/// What an agent may do: allow it, ask me first, or deny it.
#[derive(IntoElement)]
pub struct EffectControl(SegmentedControl<Effect>);

impl EffectControl {
    pub fn new(id: impl Into<ElementId>, selected: Effect) -> Self {
        let segments = [Effect::Allow, Effect::Ask, Effect::Deny]
            .map(|effect| {
                let (label, tone) = effect_face(effect);
                Segment {
                    value: effect,
                    label: label.into(),
                    tone: Some(tone),
                }
            })
            .into();
        Self(SegmentedControl {
            segments,
            segment_width: Some(px(50.)),
            ..SegmentedControl::new(id, selected)
        })
    }

    pub fn on_select(self, handler: impl Fn(&Effect, &mut Window, &mut App) + 'static) -> Self {
        Self(self.0.on_select(handler))
    }
}

fn effect_face(effect: Effect) -> (&'static str, Tone) {
    match effect {
        Effect::Allow => ("Allow", Tone::Success),
        Effect::Ask => ("Ask", Tone::Warning),
        Effect::Deny => ("Deny", Tone::Danger),
    }
}

impl RenderOnce for EffectControl {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.0
    }
}
