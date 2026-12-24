use datawicket_core::catalog::{ObjectKind, ObjectRef, Relation};

use super::{
    content::{Content, Fields, Page},
    diagram::{Diagram, diagram, full_name},
    schema::SchemaField,
};
use crate::search_list::Step;

/// What is on the page, as far as it matches the words in the search box.
pub struct Listing {
    pub content: Content,
    pub page: Page,
    /// In small letters.
    words: Vec<String>,
    pub rows: Vec<Row>,
    /// A field or an index. It stays selected when the list changes, unless it is gone.
    selected: Option<Row>,
    pub diagram: Option<Diagram>,
    /// Places in the content.
    pub constraints: Vec<usize>,
}

/// Numbers are places in the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Title(Section),
    Header(Section),
    Field(usize),
    Index(usize),
    Nothing(Section),
    Space,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Columns,
    Indexes,
}

impl Listing {
    pub fn new(content: Content) -> Self {
        let mut listing = Self {
            page: content.first_page(),
            content,
            words: Vec::new(),
            rows: Vec::new(),
            selected: None,
            diagram: None,
            constraints: Vec::new(),
        };
        listing.list(None);
        listing
    }

    /// Newer content of the same object.
    pub fn replace(&mut self, content: Content) {
        let position = self.position();
        self.selected = self.selected.and_then(|row| self.same_in(&content, row));
        self.content = content;
        if !self.content.pages.contains(&self.page) {
            self.page = self.content.first_page();
        }
        self.list(position);
    }

    pub fn turn_to(&mut self, page: Page) {
        self.page = page;
        self.selected = None;
        self.list(None);
    }

    pub fn search(&mut self, typed: &str) {
        self.words = typed
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        self.list(None);
    }

    pub fn is_searched(&self) -> bool {
        !self.words.is_empty()
    }

    /// `before` is where the selected row was.
    fn list(&mut self, before: Option<usize>) {
        self.rows = match self.page {
            Page::Structure => self.structure_rows(),
            Page::Schema => self.fields().into_iter().map(Row::Field).collect(),
            Page::Indexes => self.indexes().into_iter().map(Row::Index).collect(),
            Page::Definition | Page::Source => Vec::new(),
        };
        let constraints = self.content.constraints.iter().enumerate();
        self.constraints = constraints
            .filter(|(_, it)| self.is_wanted(&[&it.name, &it.definition]))
            .map(|(position, _)| position)
            .collect();
        self.diagram = self.linked();
        if self.position().is_none() {
            self.selected = self.selected_at_first(before);
        }
    }

    /// The panel beside these two is about the selected one, so there always is one. Nothing has to
    /// be selected to read a table.
    fn selected_at_first(&self, before: Option<usize>) -> Option<Row> {
        match self.page {
            Page::Schema | Page::Indexes => {
                let last = self.rows.len().checked_sub(1)?;
                self.rows.get(before.unwrap_or(0).min(last)).copied()
            }
            Page::Structure | Page::Definition | Page::Source => None,
        }
    }

    fn structure_rows(&self) -> Vec<Row> {
        let (fields, indexes) = (self.fields(), self.indexes());
        let section = |section, rows: Vec<Row>| {
            let rows = match rows.is_empty() {
                true => vec![Row::Nothing(section)],
                false => [Row::Header(section)].into_iter().chain(rows).collect(),
            };
            [Row::Title(section)].into_iter().chain(rows)
        };
        let columns = section(
            Section::Columns,
            fields.into_iter().map(Row::Field).collect(),
        );
        // Most views cannot have an index.
        let has_indexes =
            self.kind() == Some(ObjectKind::Table) || !self.content.indexes().is_empty();
        let indexes = section(
            Section::Indexes,
            indexes.into_iter().map(Row::Index).collect(),
        );
        let indexes = [Row::Space].into_iter().chain(indexes);
        columns
            .chain(has_indexes.then_some(indexes).into_iter().flatten())
            .collect()
    }

    fn kind(&self) -> Option<ObjectKind> {
        Some(self.content.detail()?.object.kind)
    }

    fn fields(&self) -> Vec<usize> {
        match &self.content.fields {
            Fields::Declared(columns) => (0..columns.len())
                .filter(|at| {
                    let column = &columns[*at];
                    self.is_wanted(&[&column.name, &column.type_name, &column.default])
                })
                .collect(),
            Fields::Sampled(fields) => self.sampled_fields(fields),
        }
    }

    /// With the fields that the found ones are in. Those come before what is in them.
    fn sampled_fields(&self, fields: &[SchemaField]) -> Vec<usize> {
        let mut inside: &[String] = &[];
        let mut found = Vec::new();
        for (at, field) in fields.iter().enumerate().rev() {
            let holds_found = inside.len() > field.path.len() && inside.starts_with(&field.path);
            if holds_found || self.is_wanted(&[&field.full_name, &field.types]) {
                inside = &field.path;
                found.push(at);
            }
        }
        found.reverse();
        found
    }

    fn indexes(&self) -> Vec<usize> {
        let indexes = self.content.indexes();
        (0..indexes.len())
            .filter(|at| self.is_wanted(&[&indexes[*at].name, &indexes[*at].definition]))
            .collect()
    }

    fn linked(&self) -> Option<Diagram> {
        if self.page != Page::Structure {
            return None;
        }
        let detail = self.content.detail()?;
        let relations: Vec<_> = detail
            .relations
            .iter()
            .filter(|it| self.is_wanted_relation(it, &detail.object))
            .collect();
        diagram(detail, &relations)
    }

    fn is_wanted(&self, texts: &[impl AsRef<str>]) -> bool {
        if self.words.is_empty() {
            return true;
        }
        let texts: Vec<_> = texts.iter().map(AsRef::as_ref).collect();
        let text = texts.join(" ").to_lowercase();
        self.words.iter().all(|word| text.contains(word))
    }

    /// Found by the other table and by the columns at both ends.
    fn is_wanted_relation(&self, relation: &Relation, this: &ObjectRef) -> bool {
        let other = match relation.from == *this {
            true => &relation.to,
            false => &relation.from,
        };
        let columns = relation.from_fields.iter().chain(&relation.to_fields);
        let name = full_name(other);
        let names: Vec<_> = [&name].into_iter().chain(columns).collect();
        self.is_wanted(&names)
    }

    /// Where the field or index of this row is in newer content.
    fn same_in(&self, newer: &Content, row: Row) -> Option<Row> {
        let (now, newer) = (self.content.detail()?, newer.detail()?);
        match row {
            Row::Field(at) => {
                let path = &now.fields.get(at)?.path;
                let at = newer.fields.iter().position(|it| it.path == *path)?;
                Some(Row::Field(at))
            }
            Row::Index(at) => {
                let name = &now.indexes.as_ref()?.get(at)?.name;
                let mut newer = newer.indexes.iter().flatten();
                let at = newer.position(|it| it.name == *name)?;
                Some(Row::Index(at))
            }
            Row::Title(_) | Row::Header(_) | Row::Nothing(_) | Row::Space => None,
        }
    }

    pub fn position(&self) -> Option<usize> {
        let selected = self.selected?;
        self.rows.iter().position(|row| *row == selected)
    }

    /// `None` when it is not on the page.
    pub fn selected(&self) -> Option<Row> {
        self.position().and(self.selected)
    }

    pub fn select(&mut self, row: Row) {
        if row.can_be_selected() {
            self.selected = Some(row);
        }
    }

    /// Stays where it is at either end.
    pub fn step(&mut self, step: Step) {
        let next = match (step, self.position()) {
            (Step::Next, None) => self.rows.iter().find(|row| row.can_be_selected()),
            (Step::Next, Some(at)) => self.rows[at + 1..].iter().find(|row| row.can_be_selected()),
            (Step::Previous, at) => {
                let before = &self.rows[..at.unwrap_or(0)];
                before.iter().rfind(|row| row.can_be_selected())
            }
        };
        self.selected = next.copied().or(self.selected());
    }

    /// The table that the selected row links to.
    pub fn points_to(&self) -> Option<&ObjectRef> {
        let Row::Field(at) = self.selected()? else {
            return None;
        };
        self.content.points_to(at)
    }
}

impl Row {
    pub fn can_be_selected(self) -> bool {
        match self {
            Self::Field(_) | Self::Index(_) => true,
            Self::Title(_) | Self::Header(_) | Self::Nothing(_) | Self::Space => false,
        }
    }
}
