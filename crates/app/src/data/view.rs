use datawicket_core::{browse::Test, engine::Returns};
use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, EmptyState, Icon, IconName, PickerChip, Pill, Tone, code_text,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable, FontFeatures, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    ElementExt, Sizable,
    input::{Editor, GutterStyle, Undo},
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
};

use super::{
    DataEvent, DataView, Described, InWindow, Shown,
    edits::CannotEdit,
    keys::{
        AddRow, CopyRow, DeleteRows, EditAsText, FilterByValue, LeaveOutValue, OpenLinkedRow,
        SetNull, VIEW,
    },
    paging::{Next, Total, how_many},
};
use crate::{
    actions::{CancelEdit, CancelRun, EditCell, Find, Refresh, Save},
    complete::with_completion,
    console::Access,
    grid::one_line,
    structure::{Page, Remedy, Segment, pages, segments, trouble_view},
};

/// Below this the filter needs the room more than words on buttons do.
const WIDE: Pixels = px(960.);

/// A menu with more would not be read, and there is a filter box.
const MOST_SORTS: usize = 200;

impl DataView {
    fn toolbar(&self, (window, cx): InWindow<'_, '_>) -> Div {
        div()
            .min_h(px(44.))
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(7.))
            .border_b_1()
            .border_color(cx.tokens().line)
            .children(self.segments(cx))
            .child(self.filter_box((window, cx)))
            .child(self.sort_picker(cx))
            .children(self.add_button(cx))
            .children(self.read_route(cx))
            .children(self.access_pill(cx))
            .child(self.query_button(cx))
    }

    fn is_wide(&self) -> bool {
        self.width >= WIDE
    }

    fn query_button(&self, cx: &mut Context<Self>) -> Button {
        let label = "Open as query";
        let button = match self.is_wide() {
            true => Button::new(label).icon(IconName::Terminal),
            false => Button::icon_only(IconName::Terminal, label),
        };
        button.on_click(cx.listener(|view, _, window, cx| view.open_as_query((window, cx))))
    }

    fn segments(&self, cx: &mut Context<Self>) -> Option<datawicket_ui::SegmentedControl<Segment>> {
        let kind = self.object.kind;
        let pages: Vec<Page> = pages(kind, self.detail().map(AsRef::as_ref));
        let turn = cx.listener(|_, segment: &Segment, _, cx| match segment {
            Segment::Rows => {}
            Segment::Page(page) => cx.emit(DataEvent::TurnTo(*page)),
        });
        segments((kind, &pages, Segment::Rows), turn)
    }

    fn filter_box(&self, (window, cx): InWindow<'_, '_>) -> Div {
        let tokens = cx.tokens();
        let is_filtered = self.wanted.filter.is_some();
        let has_keyboard = self.filter.editor.focus_handle(cx).is_focused(window);
        let color = match is_filtered {
            true => tokens.accent,
            false => tokens.muted,
        };
        let lead = self
            .filter
            .lead
            .map(|lead| code_text(lead).flex_none().text_color(tokens.code_keyword));
        div()
            .flex_1()
            .min_w(px(240.))
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(tokens.strong_line)
            // What the editor puts behind the line that is typed in.
            .when(has_keyboard, |field| field.bg(tokens.hover))
            .child(
                div()
                    .flex_none()
                    .text_color(color)
                    .child(Icon::from(IconName::Filter).size(px(14.))),
            )
            .children(lead)
            .child(div().flex_1().min_w_0().child(self.typed_filter(cx)))
            .when(is_filtered, |field| {
                let clear = Button::icon_only(IconName::Close, "Show everything");
                field.child(clear.on_click(cx.listener(|view, _, window, cx| {
                    view.filter.show("", (window, cx));
                    view.apply_filter((window, cx));
                })))
            })
    }

    fn typed_filter(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let editor = Editor::new(&self.filter.editor)
            .xsmall()
            .gutter_style(GutterStyle::default().with_gap(px(0.)))
            .h(px(20.))
            .appearance(false)
            .bordered(false)
            .line_height(px(20.))
            .aria_label("Filter");
        with_completion(
            div()
                .w_full()
                .font_features(FontFeatures::disable_ligatures())
                .child(editor),
            (&self.filter.completion, cx),
        )
    }

    fn sort_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label: SharedString = match &self.wanted.sort {
            None => self.order_at_first().into(),
            Some(sort) => {
                let arrow = match sort.descending {
                    true => crate::grid::Direction::Down.arrow(),
                    false => crate::grid::Direction::Up.arrow(),
                };
                format!("{} {arrow}", one_line(&sort.path.join("."))).into()
            }
        };
        let most = match self.is_wide() {
            true => px(180.),
            false => px(100.),
        };
        let label = div().max_w(most).truncate().child(label);
        let view = cx.weak_entity();
        PickerChip::new("Sort by", label).dropdown_menu(move |menu, _, cx| {
            let Some(view) = view.upgrade() else {
                return menu;
            };
            let at_first = view.read(cx).order_at_first();
            let fields = view.read(cx).sortable().into_iter().take(MOST_SORTS);
            let as_they_come = view.clone();
            let none = PopupMenuItem::new(at_first).on_click(move |_, window, cx| {
                as_they_come.update(cx, |view, cx| view.sort_by(None, (window, cx)));
            });
            let menu = menu.scrollable(true).max_h(px(400.)).item(none).separator();
            fields.fold(menu, |menu: PopupMenu, path| {
                menu.item(sort_item(path, view.clone()))
            })
        })
    }

    /// Of rows that nobody sorted.
    pub(super) fn order_at_first(&self) -> &'static str {
        let order = self.shown.as_ref().map(|shown| &shown.order_at_first);
        match order {
            // A key goes from the last one down, and new rows mostly have the highest.
            Some(Some(_)) => "Newest first",
            Some(None) | None => "Unsorted",
        }
    }

    /// Only where it would work once writes are allowed.
    fn add_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let label = match self.returns {
            Returns::Rows => "Add a row",
            Returns::Documents => "Add a document",
        };
        self.key().ok().map(|_| {
            Button::icon_only(IconName::Plus, label)
                .on_click(cx.listener(|view, _, window, cx| view.add_row((window, cx))))
        })
    }

    fn read_route(&self, cx: &mut Context<Self>) -> Option<Pill> {
        let toggle = self.can_switch_reads().then(|| {
            cx.listener(|view, _, window, cx| {
                view.toggle_reads((window, cx));
            })
        });
        self.reads.pill(&self.connection.target, toggle)
    }

    fn can_switch_reads(&self) -> bool {
        !self.has_unsaved()
            && self.reading.is_none()
            && self.signing_in.is_none()
            && self.whereabouts == super::Whereabouts::Here
    }

    pub(super) fn toggle_reads(&mut self, (window, cx): InWindow<'_, '_>) {
        if !self.can_switch_reads() {
            return;
        }
        self.reads = self.reads.toggled();
        self.forget_places(cx);
        self.shown = None;
        self.asking = None;
        self.described = Described::NotKnown;
        self.describe(cx);
        self.read((self.wanted.clone(), super::Reach::Start), (window, cx));
    }

    fn access_pill(&self, cx: &mut Context<Self>) -> Option<Pill> {
        self.key().ok()?;
        let toggle = cx.listener(|view, _, window, cx| view.toggle_access((window, cx)));
        Some(match self.access {
            Access::ReadOnly => Pill::new("Read only")
                .icon(IconName::Lock)
                .on_click("Allow writes in this tab", toggle),
            Access::Writable => Pill::new("Writes allowed")
                .tone(Tone::Warning)
                .on_click("Make this tab read only", toggle),
        })
    }

    fn rows(&self, cx: &App) -> AnyElement {
        let nothing =
            |title: SharedString, message| EmptyState::new(title, message).into_any_element();
        match &self.shown {
            Some(shown) if shown.sheet.len(cx) == 0 => {
                let message = match shown.question.filter {
                    Some(_) => "Nothing meets the filter.",
                    None => "There is nothing in it yet.",
                };
                // The names of the columns are still worth seeing.
                match self.returns {
                    Returns::Rows => div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .child(div().h(px(32.)).flex_none().child(shown.sheet.element()))
                        .child(nothing(format!("No {}s", self.thing()).into(), message))
                        .into_any_element(),
                    Returns::Documents => nothing("No documents".into(), message),
                }
            }
            Some(shown) => shown.sheet.element(),
            None => div()
                .p(px(16.))
                .text_color(cx.tokens().dim)
                .children(self.is_waiting().then_some("Asking the server…"))
                .into_any_element(),
        }
    }

    fn know_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            cx.notify();
        }
    }

    fn is_waiting(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(super::Reading::is_visible)
    }

    /// Said under the rows, about what is on screen and not about what was asked.
    pub fn footer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.shown.as_ref()?;
        let words = self.count_words(shown, cx);
        let can_count = match (&shown.next, shown.total) {
            (Next::End, _) | (_, Total::Exactly(_)) => false,
            (Next::After(_) | Next::OnlyFirst | Next::Full, Total::Unknown | Total::About(_)) => {
                true
            }
        };
        let count = match shown.counting {
            Some(_) => Some(div().child("Counting…").into_any_element()),
            None => can_count.then(|| {
                Button::new("Count exactly")
                    .kind(ButtonKind::Quiet)
                    .on_click(cx.listener(|view, _, _, cx| view.count_exactly(cx)))
                    .into_any_element()
            }),
        };
        let thing = self.thing();
        let hints = match self.key() {
            Ok(_) if self.can_edit_selected(cx) => format!("↵ edit   Space open {thing}"),
            Ok(_) => format!("Space open {thing}"),
            Err(CannotEdit::NotDescribed) => match &self.described {
                Described::Asking => String::new(),
                Described::Known(_) | Described::NotKnown => {
                    format!("Cannot be changed. The server does not say what a {thing} is made of.")
                }
            },
            Err(CannotEdit::NoKey) => "Cannot be changed. The table has no primary key.".into(),
            Err(CannotEdit::NotATable) => {
                "Cannot be changed. The rows come from other tables.".into()
            }
        };
        Some(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(div().min_w_0().truncate().child(words))
                .children(count)
                .child(div().flex_1())
                .child(div().min_w_0().truncate().child(hints))
                .into_any_element(),
        )
    }

    pub(super) fn count_words(&self, shown: &Shown, cx: &App) -> String {
        let loaded = self.loaded(shown, cx);
        let words = how_many((loaded, self.thing()), (&shown.next, shown.total));
        let doing = self.reading.as_ref().filter(|it| it.is_visible());
        match doing.map(|it| it.brings_other_rows()) {
            Some(true) => format!("{words} · reading…"),
            Some(false) => format!("{words} · reading more…"),
            None if self.trouble.is_some() => format!("{words} · from before"),
            None => words,
        }
    }

    fn with_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|view, _: &EditCell, window, cx| {
                view.edit_selected((window, cx));
            }))
            .on_action(cx.listener(|view, _: &EditAsText, window, cx| {
                view.edit_as_text((window, cx));
            }))
            .on_action(cx.listener(|view, _: &CancelEdit, window, cx| {
                view.stop_editing((window, cx));
            }))
            .on_action(cx.listener(|view, _: &SetNull, window, cx| view.set_null((window, cx))))
            .on_action(cx.listener(|view, _: &AddRow, window, cx| view.add_row((window, cx))))
            .on_action(cx.listener(|view, _: &CopyRow, window, cx| view.copy_row((window, cx))))
            .on_action(cx.listener(|view, _: &DeleteRows, window, cx| {
                view.delete_rows((window, cx));
            }))
            .on_action(cx.listener(|view, _: &Undo, window, cx| view.undo((window, cx))))
            .on_action(cx.listener(|view, _: &FilterByValue, window, cx| {
                view.filter_by_value(Test::Is, (window, cx));
            }))
            .on_action(cx.listener(|view, _: &LeaveOutValue, window, cx| {
                view.filter_by_value(Test::IsNot, (window, cx));
            }))
            .on_action(cx.listener(|view, _: &OpenLinkedRow, _, cx| view.open_linked(cx)))
            .on_action(cx.listener(|view, _: &Refresh, window, cx| view.refresh((window, cx))))
            .on_action(cx.listener(|view, _: &Find, window, cx| {
                let editor = view.filter.editor.clone();
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            }))
    }
}

fn sort_item(path: Vec<String>, view: Entity<DataView>) -> PopupMenuItem {
    PopupMenuItem::new(one_line(&path.join("."))).on_click(move |_, window, cx| {
        view.update(cx, |view, cx| view.turn_sort(path.clone(), (window, cx)));
    })
}

impl Render for DataView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let put_right = cx.listener(|view, remedy: &Remedy, window, cx| {
            view.put_right(remedy, (window, cx));
        });
        let signing_in = self.signing_in.as_ref().map(|it| &it.trouble);
        let trouble = signing_in
            .or(self.trouble.as_ref())
            .map(|trouble| trouble_view(("trouble", trouble), put_right, window));
        let measured = cx.weak_entity();
        let has_unsaved = self.has_unsaved();
        let view = Self::with_actions(div().key_context(VIEW), cx);
        view.when(self.signing_in.is_some(), |view| {
            view.on_action(cx.listener(|view, _: &CancelRun, _, cx| view.cancel_sign_in(cx)))
        })
        .when(has_unsaved, |view| {
            view.on_action(cx.listener(|view, _: &Save, window, cx| view.save((window, cx))))
        })
        .on_prepaint(move |bounds, _, cx| {
            // The tab may be closed by now.
            measured
                .update(cx, |view, cx| view.know_width(bounds.size.width, cx))
                .unwrap_or(());
        })
        .size_full()
        .flex()
        .flex_col()
        .child(self.toolbar((window, cx)))
        .children(trouble)
        .child(
            // It has the keyboard before there is anything to show, so that shortcuts work.
            div()
                .when(self.shown.is_none(), |rows| rows.track_focus(&self.focus))
                .flex_1()
                .min_h_0()
                .font_features(FontFeatures::disable_ligatures())
                .child(self.rows(cx)),
        )
        .child(self.below_rows(window, cx))
    }
}
