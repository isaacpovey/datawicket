use datawicket_core::{
    connection::{
        Connection, ConnectionId, HostPort, READ_PREFERENCE, Reader, ReaderSource, Target,
    },
    engine::Routing,
};
use datawicket_ui::{PickerChip, SegmentedControl};
use gpui::{AnyElement, App, Context, Div, Entity, IntoElement, ParentElement, Styled, div};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};

use super::{
    ConnectionForm,
    choices::{Field, Gap},
    draft::{Draft, Picked, host_port},
    fields::{full_width, labelled},
    trouble::Trouble,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadFrom {
    Writer,
    Address,
    Saved(ConnectionId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReaderUnavailable {
    Fail,
    UseWriter,
}

impl ReadFrom {
    pub fn of(target: &Target) -> Self {
        match target.reader.as_ref().map(|reader| &reader.source) {
            None => Self::Writer,
            Some(ReaderSource::Address(_)) => Self::Address,
            Some(ReaderSource::Saved(id)) => Self::Saved(*id),
        }
    }

    pub fn address(target: &Target) -> Option<&HostPort> {
        match &target.reader.as_ref()?.source {
            ReaderSource::Address(address) => Some(address),
            ReaderSource::Saved(_) => None,
        }
    }
}

impl Draft {
    pub(super) fn read_from(&self) -> ReadFrom {
        match self.picked.engine.descriptor().routing {
            Routing::Replica => self.picked.read_from,
            Routing::ReadPreference | Routing::None => ReadFrom::Writer,
        }
    }

    pub(super) fn has_reader(&self) -> bool {
        self.read_from() != ReadFrom::Writer
    }

    pub(super) fn reader(&self) -> Option<Reader> {
        let source = match self.read_from() {
            ReadFrom::Writer => return None,
            ReadFrom::Saved(id) => ReaderSource::Saved(id),
            ReadFrom::Address => {
                let port = self.picked.engine.descriptor().default_port;
                let text = &self.texts.reader;
                if text.contains(',') {
                    return None;
                }
                ReaderSource::Address(host_port(text, port)?)
            }
        };
        Some(Reader {
            source,
            fallback: self.picked.fallback == ReaderUnavailable::UseWriter,
        })
    }

    pub(super) fn missing_reader(&self) -> Option<(Field, String)> {
        (self.has_reader() && self.reader().is_none())
            .then(|| (Field::ReaderHost, "Enter one host or host:port".to_owned()))
    }
}

impl Picked {
    pub(super) fn target_options(&self) -> Vec<(String, String)> {
        let mut options = self.options.clone();
        if self.engine.descriptor().routing != Routing::ReadPreference {
            options.retain(|(key, _)| !key.eq_ignore_ascii_case(READ_PREFERENCE));
        }
        options
    }

    pub(super) fn with_preference(mut self, preference: &'static str) -> Self {
        self.options
            .retain(|(key, _)| !key.eq_ignore_ascii_case(READ_PREFERENCE));
        self.options
            .push((READ_PREFERENCE.to_owned(), preference.to_owned()));
        self
    }
}

impl ConnectionForm {
    pub(super) fn routing(&self, cx: &mut Context<Self>) -> Option<Div> {
        let mut row = div().flex().gap(super::view::GAP);
        match self.draft.picked.engine.descriptor().routing {
            Routing::None => return None,
            Routing::Replica => {
                row = row.child(self.field(Field::Reader, cx).flex_1().w_0());
                if self.draft.read_from() == ReadFrom::Address {
                    row = row.child(self.field(Field::ReaderHost, cx).flex_1().w_0());
                }
                if self.draft.has_reader() {
                    let fallback = self.fallback(cx);
                    return Some(
                        div()
                            .flex()
                            .flex_col()
                            .gap(super::view::GAP)
                            .child(row)
                            .child(fallback),
                    );
                }
            }
            Routing::ReadPreference => row = row.child(self.preference(cx).flex_1().w_0()),
        }
        Some(row.child(div().flex_1().w_0()))
    }

    pub(super) fn saved_reader(&self, cx: &App) -> Option<Connection> {
        let ReadFrom::Saved(id) = self.draft.read_from() else {
            return None;
        };
        let reader = &self.services.known.read(cx).find(id)?.saved;
        self.draft
            .connection()
            .can_pair_with(reader)
            .then(|| reader.clone())
    }

    pub(super) fn invalid_pair(&self, cx: &App) -> Option<Gap> {
        (matches!(self.draft.read_from(), ReadFrom::Saved(_)) && self.saved_reader(cx).is_none())
            .then(|| Gap {
                field: Field::Reader,
                advice: "Choose a reader for this database and environment".to_owned(),
            })
    }

    pub(super) fn reader_conflict(&self, edited: &Connection, cx: &App) -> Option<Trouble> {
        let before = self.draft.origin.saved.as_deref()?;
        let affected: Vec<_> = self
            .services
            .known
            .read(cx)
            .all()
            .iter()
            .map(|writer| &writer.saved)
            .filter(|writer| writer.loses_reader((before, edited)))
            .map(|writer| writer.name.clone())
            .collect();
        (!affected.is_empty()).then(|| Trouble::in_use_as_reader(&affected))
    }

    pub(super) fn reader_menu(&self, cx: &Context<Self>) -> AnyElement {
        let known = self.services.known.clone();
        let form = cx.entity();
        let name = match self.draft.read_from() {
            ReadFrom::Writer => "Use writer".to_owned(),
            ReadFrom::Address => "Separate address".to_owned(),
            ReadFrom::Saved(id) => known.read(cx).find(id).map_or_else(
                || "Unavailable reader".to_owned(),
                |connection| connection.saved.name.clone(),
            ),
        };
        let picker = PickerChip::new("Reader", div().min_w_0().truncate().child(name))
            .as_field()
            .dropdown_menu(move |menu, _, cx| {
                let writer = form.read(cx).draft.connection();
                let menu = menu
                    .item(pick(&form, ReadFrom::Writer, "Use writer"))
                    .item(pick(&form, ReadFrom::Address, "Separate address"));
                known
                    .read(cx)
                    .all()
                    .iter()
                    .filter(|other| writer.can_pair_with(&other.saved))
                    .fold(menu, |menu, other| {
                        menu.item(pick(&form, ReadFrom::Saved(other.id), &other.saved.name))
                    })
            });
        full_width(picker).into_any_element()
    }

    fn fallback(&self, cx: &Context<Self>) -> Div {
        let form = cx.entity();
        let control = SegmentedControl::new("Reader unavailable", self.draft.picked.fallback)
            .segment(ReaderUnavailable::Fail, "Fail read")
            .segment(ReaderUnavailable::UseWriter, "Use writer")
            .on_select(move |fallback, window, cx| {
                form.update(cx, |form, cx| {
                    form.pick(
                        |picked| Picked {
                            fallback: *fallback,
                            ..picked
                        },
                        (window, cx),
                    );
                });
            });
        labelled("Reader unavailable", None, cx).child(control)
    }

    fn preference(&self, cx: &Context<Self>) -> Div {
        let form = cx.entity();
        let target = self.draft.connection().target;
        let name = target.read_preference().unwrap_or("primary").to_owned();
        let picker = PickerChip::new("Read preference", div().child(name))
            .as_field()
            .dropdown_menu(move |menu, _, _| {
                [
                    "primary",
                    "primaryPreferred",
                    "secondary",
                    "secondaryPreferred",
                    "nearest",
                ]
                .into_iter()
                .fold(menu, |menu, value| menu.item(preference_item(&form, value)))
            });
        labelled("Read preference", None, cx).child(full_width(picker))
    }
}

fn pick(form: &Entity<ConnectionForm>, read_from: ReadFrom, name: &str) -> PopupMenuItem {
    let form = form.clone();
    PopupMenuItem::new(name.to_owned()).on_click(move |_, window, cx| {
        form.update(cx, |form, cx| {
            form.pick(
                |picked| Picked {
                    read_from,
                    ..picked
                },
                (window, cx),
            );
        });
    })
}

fn preference_item(form: &Entity<ConnectionForm>, value: &'static str) -> PopupMenuItem {
    let form = form.clone();
    PopupMenuItem::new(value).on_click(move |_, window, cx| {
        form.update(cx, |form, cx| {
            form.pick(|picked| picked.with_preference(value), (window, cx));
        });
    })
}
