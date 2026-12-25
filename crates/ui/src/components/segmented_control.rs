use std::rc::Rc;

use datawicket_access::Effect;
use gpui::{
    App, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
    accesskit::{Role, Toggled},
    div,
    prelude::FluentBuilder,
    px,
};
use gpui_component::tooltip::Tooltip;

use super::Tone;
use crate::{
    focus::{FocusRing, ring},
    tokens::{ActiveTokens, CONTROL_HEIGHT, CONTROL_RADIUS, Tokens},
};

type SelectHandler<T> = Rc<dyn Fn(&T, &mut Window, &mut App)>;

struct Segment<T> {
    value: T,
    label: SharedString,
    /// Colour when selected. Plain when there is none.
    tone: Option<Tone>,
    /// Why it cannot be picked now.
    obstacle: Option<SharedString>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// In one frame.
    Joined,
    /// Each in a frame of its own.
    Separate,
}

/// Where the keyboard reaches the segments.
enum Keyboard<T> {
    /// Each with Tab.
    OnEachSegment,
    /// The list that the control is in moves between them, and is at this one now.
    InAList(Option<T>),
}

impl<T> Segment<T> {
    fn face(&self, (index, is_selected): (usize, bool), tokens: &Tokens) -> Stateful<Div> {
        let (color, fill) = self.selected_colors(tokens);
        let name = match &self.obstacle {
            Some(obstacle) => format!("{}. {obstacle}", self.label).into(),
            None => self.label.clone(),
        };
        div()
            .id(index)
            .role(Role::RadioButton)
            .aria_label(name)
            .aria_toggled(Toggled::from(is_selected))
            .flex()
            .items_center()
            .justify_center()
            .when(is_selected, |button| button.bg(fill).text_color(color))
            .child(match self.obstacle {
                Some(_) => div().opacity(0.5).child(self.label.clone()),
                None => div().child(self.label.clone()),
            })
            .when_some(self.obstacle.clone(), |button, obstacle| {
                button.tooltip(move |window, cx| Tooltip::new(obstacle.clone()).build(window, cx))
            })
    }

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
    layout: Layout,
    keyboard: Keyboard<T>,
    on_select: Option<SelectHandler<T>>,
}

impl<T: PartialEq + 'static> SegmentedControl<T> {
    pub fn new(id: impl Into<ElementId>, selected: T) -> Self {
        Self {
            id: id.into(),
            selected,
            segments: Vec::new(),
            segment_width: None,
            layout: Layout::Joined,
            keyboard: Keyboard::OnEachSegment,
            on_select: None,
        }
    }

    pub fn segment(mut self, value: T, label: impl Into<SharedString>) -> Self {
        self.segments.push(Segment {
            value,
            label: label.into(),
            tone: None,
            obstacle: None,
        });
        self
    }

    /// Greys out the last segment and shows the reason on hover. The handler still hears of a
    /// click on it, so that a view can say the reason to people who use the keyboard.
    pub fn unless(mut self, obstacle: Option<impl Into<SharedString>>) -> Self {
        if let Some(last) = self.segments.last_mut() {
            last.obstacle = obstacle.map(Into::into);
        }
        self
    }

    pub fn separate(self) -> Self {
        Self {
            layout: Layout::Separate,
            ..self
        }
    }

    pub fn on_select(self, handler: impl Fn(&T, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_select: Some(Rc::new(handler)),
            ..self
        }
    }
}

impl Layout {
    fn frame(self, group: Stateful<Div>, tokens: &Tokens) -> Stateful<Div> {
        match self {
            Self::Joined => group
                .gap(px(1.))
                .p(px(2.))
                .border_1()
                .border_color(tokens.strong_line)
                .rounded(px(7.))
                .text_size(px(12.)),
            Self::Separate => group.gap(px(8.)),
        }
    }

    fn button(self, button: Stateful<Div>, tokens: &Tokens) -> Stateful<Div> {
        match self {
            Self::Joined => button.h(px(22.)).rounded(px(5.)),
            Self::Separate => button
                .h(CONTROL_HEIGHT)
                .rounded(CONTROL_RADIUS)
                .border_1()
                .border_color(tokens.strong_line),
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
            layout,
            keyboard,
            on_select,
        } = self;
        let buttons = segments.into_iter().enumerate().map(|(index, segment)| {
            let button = segment.face((index, segment.value == selected), tokens);
            layout
                .button(button, tokens)
                .map(|button| match segment_width {
                    Some(width) => button.w(width),
                    None => button.px(px(10.)),
                })
                .map(|button| match &keyboard {
                    Keyboard::OnEachSegment => button.focus_ring(tokens),
                    Keyboard::InAList(at) => button
                        .when(at.as_ref() == Some(&segment.value), |button| {
                            button.shadow(vec![ring(tokens)])
                        }),
                })
                .when_some(on_select.clone(), |button, on_select| {
                    button.on_click(move |_, window, cx| on_select(&segment.value, window, cx))
                })
        });
        let group = div()
            .id(id)
            .role(Role::RadioGroup)
            .flex()
            .flex_none()
            .text_color(segment_width.map_or(tokens.muted, |_| tokens.dim));
        layout.frame(group, tokens).children(buttons)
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
                    obstacle: None,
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

    /// For a list in which the arrow keys move between controls. Tab passes over this one, and
    /// the ring is around `effect`.
    pub fn in_a_list(self, effect: Option<Effect>) -> Self {
        Self(SegmentedControl {
            keyboard: Keyboard::InAList(effect),
            ..self.0
        })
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
