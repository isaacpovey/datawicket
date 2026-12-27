use std::ops::Not;

use datawicket_core::catalog::ObjectKind;
use datawicket_runtime::{ConnectionError, ConnectionSettings, Connections};
use datawicket_ui::PickerChip;
use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};

use super::{
    Console, ContentChanged,
    problem::{Problem, sentence},
    schema::DEFAULT_SCHEMA,
    work::Work,
};
use crate::{complete::Stale, grid::one_line, read_route::ReadRoute};

/// What a run can start out in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Place {
    Database,
    Schema,
}

/// What a menu is about.
struct Choice {
    place: Place,
    /// Before anything in the menu is clicked.
    chosen: Option<String>,
    console: WeakEntity<Console>,
}

/// What the picker offers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Offer {
    Loading,
    Names(Vec<String>),
    Failed(SharedString),
}

impl Console {
    /// Only for engines where a run can start in any database.
    pub(super) fn database_picker(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let database = self.database(cx)?;
        Some(picker((Place::Database, Some(database)), cx))
    }

    /// Where the next run starts out.
    pub(super) fn database(&self, cx: &App) -> Option<String> {
        self.name_of(self.link.as_ref()?.database.as_ref(), cx)
    }

    /// Where the results came from, once that is not what the picker says.
    pub(super) fn earlier_database(&self, cx: &App) -> Option<String> {
        let shown = self.shown.as_ref()?;
        let database = self.name_of(shown.database.as_ref(), cx);
        database.filter(|earlier| self.database(cx).as_ref() != Some(earlier))
    }

    /// After every change to [`Self::database`].
    pub(super) fn suggest_in_database(&self, cx: &mut Context<Self>) {
        let database = self.database(cx).unwrap_or_default();
        self.completion
            .update(cx, |completion, cx| completion.set_database(database, cx));
    }

    fn name_of(&self, chosen: Option<&String>, cx: &App) -> Option<String> {
        let databases = self.connection(cx)?.engine.descriptor().databases;
        let default = databases.default_on(&self.link.as_ref()?.connection.writer)?;
        Some(chosen.cloned().unwrap_or(default))
    }

    /// Ends a run, which was meant for the place before. An export is of results that say where
    /// they came from.
    pub(super) fn leave(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.work.as_ref().is_some_and(|work| !work.is_export()) {
            // Nobody hears any more what it changes.
            if self.work.as_ref().is_some_and(Work::may_write) {
                self.stale = Stale::Everything;
            }
            self.end_work(cx);
            self.refresh_names(cx);
            self.say(Problem::place_changed(place));
        }
        self.unstarted = None;
    }

    pub(super) fn choose_database(&mut self, name: String, cx: &mut Context<Self>) {
        if self.database(cx).is_some_and(|before| before != name) {
            self.leave(Place::Database, cx);
        }
        if let Some(link) = &mut self.link {
            link.database = Some(name);
            self.suggest_in_database(cx);
            cx.emit(ContentChanged);
            cx.notify();
        }
    }
}

pub(super) fn picker(
    (place, chosen): (Place, Option<String>),
    cx: &mut Context<Console>,
) -> impl IntoElement + use<> {
    let name = place.label(chosen.as_deref());
    let label = div()
        .id("chosen")
        .max_w(px(200.))
        .truncate()
        .child(name.clone())
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx));
    let console = cx.weak_entity();
    PickerChip::new(place.name(), label).dropdown_menu(move |menu, window, cx| {
        let known = console.read_with(cx, |console, _| {
            console.link.as_ref()?.places.get(&place).cloned()
        });
        let known = known.ok().flatten().unwrap_or_default();
        let offer = known.is_empty().not().then_some(Offer::Names(known));
        let offer = offer.unwrap_or(Offer::Loading);
        let choice = Choice {
            place,
            chosen: chosen.clone(),
            console: console.clone(),
        };
        let menu = with_offer(menu, (&offer, &choice));
        refresh((choice, offer), (window, cx));
        menu
    })
}

/// Reads the names again each time the menu opens, because a script can make another one.
fn refresh((choice, shown): (Choice, Offer), (window, cx): (&mut Window, &mut Context<PopupMenu>)) {
    let place = choice.place;
    let names = choice.console.read_with(cx, |console, _| {
        let link = console.link.as_ref()?;
        let key = (link.runner.tab, link.runner.reads);
        let names = names(
            console.services.connections.clone(),
            (link.connection.clone(), place, link.runner.reads),
        );
        Some((key, console.services.bridge.run(names)))
    });
    let Some((key, names)) = names.ok().flatten() else {
        return;
    };
    cx.spawn_in(window, async move |menu, cx| {
        // It fails only if the work panicked, and then the menu stays as it is.
        let Ok(names) = names.await else {
            return;
        };
        let remembered = choice.console.update(cx, |console, _| {
            let link = console.link.as_mut()?;
            if (link.runner.tab, link.runner.reads) != key {
                return None;
            }
            if let Ok(names) = &names {
                link.places.insert(place, names.clone());
            }
            Some(())
        });
        if !matches!(remembered, Ok(Some(()))) {
            return;
        }
        let offer = match names {
            Ok(names) => Offer::Names(names),
            Err(error) => Offer::Failed(sentence(&error.to_string()).into()),
        };
        if offer == shown {
            return;
        }
        let build =
            |menu, _: &mut Window, _: &mut Context<PopupMenu>| with_offer(menu, (&offer, &choice));
        // The menu was closed.
        menu.update_in(cx, |menu, window, cx| menu.rebuild(window, cx, build))
            .unwrap_or(());
    })
    .detach();
}

async fn names(
    connections: Connections,
    (settings, place, reads): (ConnectionSettings, Place, ReadRoute),
) -> Result<Vec<String>, ConnectionError> {
    let session = reads
        .open_at(&connections, &settings)
        .await?
        .ok_or(ConnectionError::ClosedWhileOpening)?;
    let catalog = session.catalog().await;
    let found = catalog.map_err(ConnectionError::from)?;
    let found = found.iter().filter(|it| it.object.kind == place.kind());
    Ok(found
        .filter_map(|it| it.object.path.last().cloned())
        .collect())
}

impl Place {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Database => "Database",
            Self::Schema => "Schema",
        }
    }

    fn kind(self) -> ObjectKind {
        match self {
            Self::Database => ObjectKind::Database,
            Self::Schema => ObjectKind::Schema,
        }
    }

    /// `None` where one of the names is always chosen.
    fn none_chosen(self) -> Option<&'static str> {
        match self {
            Self::Database => None,
            Self::Schema => Some(DEFAULT_SCHEMA),
        }
    }

    fn label(self, name: Option<&str>) -> SharedString {
        match (name, self.none_chosen()) {
            (None, words) => words.unwrap_or_default().into(),
            // One that really has this name.
            (Some(name), Some(words)) if name == words => format!("{name:?}").into(),
            (Some(name), _) => one_line(name),
        }
    }
}

fn with_offer(menu: PopupMenu, (offer, choice): (&Offer, &Choice)) -> PopupMenu {
    let place = choice.place;
    let menu = menu.when(place.none_chosen().is_some(), |menu| {
        menu.item(item(None, choice)).separator()
    });
    let words = |words: SharedString| PopupMenuItem::new(words).disabled(true);
    match offer {
        Offer::Loading => menu.item(words("Loading…".into())),
        Offer::Failed(reason) => menu.item(words(reason.clone())),
        Offer::Names(names) if names.is_empty() => menu.item(words(
            format!("No {}s yet", place.name().to_lowercase()).into(),
        )),
        Offer::Names(names) => names
            .iter()
            .map(|name| item(Some(name.clone()), choice))
            .fold(menu.scrollable(true).max_h(px(400.)), PopupMenu::item),
    }
}

fn item(name: Option<String>, choice: &Choice) -> PopupMenuItem {
    let (place, console) = (choice.place, choice.console.clone());
    PopupMenuItem::new(place.label(name.as_deref()))
        .checked(name == choice.chosen)
        .on_click(move |_, _, cx| {
            // The tab was closed.
            console
                .update(cx, |console, cx| console.choose((place, name.clone()), cx))
                .unwrap_or(());
        })
}
