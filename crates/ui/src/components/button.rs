use gpui::{
    App, ClickEvent, Div, FontWeight, InteractiveElement, Interactivity, IntoElement,
    ParentElement, RenderOnce, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement,
    Styled, Window, accesskit::Role, div, prelude::FluentBuilder, px, transparent_black,
};
use gpui_component::{Selectable, menu::DropdownMenu, tooltip::Tooltip};

use super::{ClickHandler, Selection};
use crate::{
    focus::FocusRing,
    icon::{Icon, IconName},
    theme::on_press,
    tokens::{ActiveTokens, CONTROL_HEIGHT, CONTROL_RADIUS, Tokens},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The one thing to do next. At most one in a view.
    Primary,
    Plain,
    Quiet,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keyboard {
    /// Reaches it with Tab.
    OnButton,
    /// Acts on the row that the button is in.
    InAList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    InView,
    Scrolls,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Face {
    Label,
    LabelWithIcon(IconName),
    IconOnly(IconName),
}

/// Runs something, or opens a menu with [`DropdownMenu`].
#[derive(IntoElement)]
pub struct Button {
    base: Stateful<Div>,
    label: SharedString,
    face: Face,
    kind: ButtonKind,
    shortcut: Option<SharedString>,
    availability: Availability,
    menu: Selection,
    keyboard: Keyboard,
    place: Place,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(label: impl Into<SharedString>) -> Self {
        let label = label.into();
        Self {
            base: div().id(label.clone()),
            label,
            face: Face::Label,
            kind: ButtonKind::Plain,
            shortcut: None,
            availability: Availability::Available,
            menu: Selection::Unselected,
            keyboard: Keyboard::OnButton,
            place: Place::InView,
            on_click: None,
        }
    }

    /// A square button. The label is shown on hover and read out by VoiceOver.
    pub fn icon_only(icon: IconName, label: impl Into<SharedString>) -> Self {
        Self {
            face: Face::IconOnly(icon),
            kind: ButtonKind::Quiet,
            ..Self::new(label)
        }
    }

    pub fn icon(self, icon: IconName) -> Self {
        Self {
            face: Face::LabelWithIcon(icon),
            ..self
        }
    }

    pub fn kind(self, kind: ButtonKind) -> Self {
        Self { kind, ..self }
    }

    pub fn shortcut(self, shortcut: impl Into<SharedString>) -> Self {
        Self {
            shortcut: Some(shortcut.into()),
            ..self
        }
    }

    pub fn availability(self, availability: Availability) -> Self {
        Self {
            availability,
            ..self
        }
    }

    /// For a row of a list that has the keyboard, and does the same with a key. Tab passes over the
    /// button, or that key would act on the row the list is at instead.
    pub fn in_a_list(self) -> Self {
        Self {
            keyboard: Keyboard::InAList,
            ..self
        }
    }

    /// For one that can be scrolled out of view, as with [`on_press`]. A button that needs a real
    /// click, because it is guarded, must not have this.
    pub fn scrolls(self) -> Self {
        Self {
            place: Place::Scrolls,
            ..self
        }
    }

    pub fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_click: Some(Box::new(handler)),
            ..self
        }
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

/// Selected while its menu is open.
impl Selectable for Button {
    fn selected(self, is_open: bool) -> Self {
        Self {
            menu: is_open.into(),
            ..self
        }
    }

    fn is_selected(&self) -> bool {
        self.menu == Selection::Selected
    }
}

impl DropdownMenu for Button {}

fn paint(button: Stateful<Div>, kind: ButtonKind, tokens: &Tokens) -> Stateful<Div> {
    let base = button.border_1();
    match kind {
        ButtonKind::Primary => base
            .bg(tokens.text)
            .border_color(transparent_black())
            .text_color(tokens.background)
            .font_weight(FontWeight::MEDIUM),
        ButtonKind::Plain => base
            .border_color(tokens.strong_line)
            .font_weight(FontWeight::MEDIUM),
        ButtonKind::Quiet => base
            .border_color(transparent_black())
            .text_color(tokens.muted),
        ButtonKind::Danger => base
            .border_color(tokens.strong_line)
            .text_color(tokens.red)
            .font_weight(FontWeight::MEDIUM),
    }
}

fn shortcut_hint(shortcut: SharedString, kind: ButtonKind, tokens: &Tokens) -> Div {
    let hint = div()
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .child(shortcut);
    match kind {
        ButtonKind::Primary => hint.opacity(0.65),
        ButtonKind::Plain | ButtonKind::Quiet | ButtonKind::Danger => hint.text_color(tokens.dim),
    }
}

fn hover_text(label: &SharedString, shortcut: Option<&SharedString>) -> SharedString {
    match shortcut {
        Some(shortcut) => format!("{label}  {shortcut}").into(),
        None => label.clone(),
    }
}

fn clickable(button: Stateful<Div>, (place, handler): (Place, ClickHandler)) -> Stateful<Div> {
    match place {
        Place::InView => button.on_click(handler),
        Place::Scrolls => on_press(button, move |(), window, cx| {
            handler(&ClickEvent::default(), window, cx);
        }),
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let kind = self.kind;
        let button = paint(self.base, kind, tokens)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .h(CONTROL_HEIGHT)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .rounded(CONTROL_RADIUS)
            .when(self.menu == Selection::Selected, |button| {
                button.bg(tokens.selected)
            });
        let button = match self.face {
            Face::Label => button.px(px(10.)).child(self.label),
            Face::LabelWithIcon(icon) => {
                button.px(px(10.)).child(Icon::from(icon)).child(self.label)
            }
            Face::IconOnly(icon) => {
                let hint = hover_text(&self.label, self.shortcut.as_ref());
                button
                    .w(CONTROL_HEIGHT)
                    .child(Icon::from(icon))
                    .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            }
        };
        let button = match (self.face, self.shortcut) {
            (Face::Label | Face::LabelWithIcon(_), Some(shortcut)) => {
                button.child(shortcut_hint(shortcut, kind, tokens))
            }
            (Face::IconOnly(_), _) | (_, None) => button,
        };
        match self.availability {
            Availability::Unavailable => button.opacity(0.5),
            Availability::Available => button
                .when(self.keyboard == Keyboard::OnButton, |button| {
                    button.focus_ring(tokens)
                })
                .hover(|style| match kind {
                    ButtonKind::Primary => style.opacity(0.9),
                    ButtonKind::Plain | ButtonKind::Quiet | ButtonKind::Danger => {
                        style.bg(tokens.hover)
                    }
                })
                .when_some(self.on_click, |button, handler| {
                    clickable(button, (self.place, handler))
                }),
        }
    }
}
