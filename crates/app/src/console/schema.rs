use datawicket_core::{
    connection::Connection,
    engine::{Language, SchemaChoice},
};
use gpui::{App, Context, Entity, IntoElement};

use super::{
    Console, ContentChanged,
    database::{Place, picker},
};
use crate::{complete::Names, grid::one_line};

/// Whatever the server looks through when nobody chose.
pub(super) const DEFAULT_SCHEMA: &str = "Default schema";

/// Consecutive runs in one schema. They share a server connection, and what an earlier one set on
/// it, such as another search path, is gone after a run elsewhere.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Stay {
    pub schema: Option<String>,
    number: u32,
}

impl Stay {
    pub fn for_run_in(&self, schema: Option<String>) -> Self {
        match self.schema == schema {
            true => self.clone(),
            false => Self {
                schema,
                number: self.number + 1,
            },
        }
    }
}

impl Console {
    /// Only for engines where a run can choose one.
    pub(super) fn schema_picker(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        match self.connection(cx)?.engine.descriptor().schemas {
            SchemaChoice::None => None,
            SchemaChoice::OnePerTab => Some(picker((Place::Schema, self.schema(cx)), cx)),
        }
    }

    /// Where the next run looks for names. `None` leaves it to the server.
    pub(super) fn schema(&self, cx: &App) -> Option<String> {
        match self.connection(cx)?.engine.descriptor().schemas {
            SchemaChoice::None => None,
            SchemaChoice::OnePerTab => self.link.as_ref()?.schema.clone(),
        }
    }

    /// Another one than the results were asked for in. The run may have read from anywhere, after
    /// a `set search_path`, so this only says what was chosen.
    pub(super) fn earlier_schema(&self, cx: &App) -> Option<String> {
        let earlier = &self.shown.as_ref()?.stay.schema;
        if *earlier == self.schema(cx) {
            return None;
        }
        Some(match earlier {
            Some(schema) => format!("Ran with {} chosen", one_line(schema)),
            None => "Ran with no schema chosen".to_owned(),
        })
    }

    pub(super) fn choose(
        &mut self,
        (place, name): (Place, Option<String>),
        cx: &mut Context<Self>,
    ) {
        match (place, name) {
            (Place::Database, None) => {}
            (Place::Database, Some(name)) => self.choose_database(name, cx),
            (Place::Schema, name) => self.choose_schema(name, cx),
        }
    }

    fn choose_schema(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.schema(cx) == name {
            return;
        }
        let Some(known) = self.connection(cx) else {
            return;
        };
        let (connection, language) = (known.saved.clone(), known.engine.descriptor().language);
        self.leave(Place::Schema, cx);
        let names = self.suggest_on((&connection, language, name.clone()), cx);
        if let Some(link) = &mut self.link {
            link.schema = name;
            link.names = names;
        }
        cx.emit(ContentChanged);
        cx.notify();
    }

    pub(super) fn suggest_on(
        &self,
        place: (&Connection, Language, Option<String>),
        cx: &mut Context<Self>,
    ) -> Entity<Names> {
        let suggested = &self.services.suggested;
        let names = suggested.update(cx, |all, cx| all.on(place, cx));
        self.completion.update(cx, |completion, cx| {
            completion.suggest_from(Some(names.clone()), cx);
        });
        names
    }
}
