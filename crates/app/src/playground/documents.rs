use datawicket_core::{engine::Column, value::Value};
use datawicket_ui::ActiveTokens;
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, Styled, Task, Window, div, px,
};

use super::fields::{ExtendedJson, Fields, items};
use crate::{
    console::count,
    grid::{Csv, Formats, Grid, GridSetup, Layout as GridLayout, Nested, TabSeparated},
    tree::{Notation, Outline, Shared, Tree},
};

/// For copying cells.
const FORMATS: Formats = &[&TabSeparated, &Csv, &ExtendedJson];
/// Every row holds a value for each of them.
const MOST_COLUMNS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Tree,
    Table,
    Json,
}

/// One value that a script left, in the ways it can be looked at.
pub struct Documents {
    root: Shared,
    layout: Layout,
    tree: Entity<Tree>,
    table: Made<Table>,
    json: Made<Entity<Tree>>,
}

struct Table {
    grid: Entity<Grid>,
    fields: usize,
}

/// Looks at every document, so it is only made once it is on screen.
enum Made<T> {
    NotYet,
    Making { _task: Task<()> },
    Ready(T),
}

impl<T> Made<T> {
    fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(made) => Some(made),
            Self::NotYet | Self::Making { .. } => None,
        }
    }
}

impl Documents {
    pub fn new((root, layout): (Shared, Layout), cx: &mut Context<Self>) -> Self {
        Self {
            tree: cx.new(|cx| Tree::new(root.clone(), cx)),
            root,
            layout,
            table: Made::NotYet,
            json: Made::NotYet,
        }
    }

    pub fn show_as(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.layout = layout;
        cx.notify();
    }

    #[cfg(test)]
    pub fn has_json(&self) -> bool {
        self.json.ready().is_some()
    }

    fn make_json(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let outline =
            cx.background_spawn(async move { Outline::everything((root.value(), Notation::Json)) });
        let task = cx.spawn(async move |documents, cx| {
            let outline = outline.await;
            // Another run replaced it.
            documents
                .update(cx, |documents, cx| {
                    let root = documents.root.clone();
                    let json = cx.new(|cx| Tree::with_outline((root, outline), cx));
                    documents.json = Made::Ready(json);
                    cx.notify();
                })
                .unwrap_or(());
        });
        self.json = Made::Making { _task: task };
    }

    fn make_table(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        let root = self.root.clone();
        let table = cx.background_spawn(async move { table_of(root.value()) });
        let task = cx.spawn_in(window, async move |documents, cx| {
            let (columns, rows, fields) = table.await;
            let setup = GridSetup {
                columns,
                formats: FORMATS,
                layout: GridLayout::Table,
                nested: Nested::Summarised,
            };
            // Another run replaced it.
            documents
                .update_in(cx, |documents, window, cx| {
                    let grid = cx.new(|cx| Grid::new(setup, window, cx));
                    grid.update(cx, |grid, cx| grid.push(rows, cx));
                    documents.table = Made::Ready(Table { grid, fields });
                    cx.notify();
                })
                .unwrap_or(());
        });
        self.table = Made::Making { _task: task };
    }

    /// Of what is selected.
    pub fn details(&self, cx: &App) -> Option<AnyElement> {
        match self.layout {
            Layout::Tree => Tree::details(&self.tree, cx),
            Layout::Table => self.table.ready()?.grid.read(cx).details(cx),
            Layout::Json => Tree::details(self.json.ready()?, cx),
        }
    }

    fn table(&self, cx: &App) -> Option<Div> {
        let Table { grid, fields } = self.table.ready()?;
        let note = (*fields > MOST_COLUMNS).then(|| {
            let fields = u64::try_from(*fields).unwrap_or(u64::MAX);
            div()
                .flex_none()
                .px(px(16.))
                .py(px(6.))
                .border_t_1()
                .border_color(cx.tokens().line)
                .text_color(cx.tokens().amber)
                .child(format!(
                    "Shows {MOST_COLUMNS} of {}. The tree has all of them.",
                    count(fields, "field")
                ))
        });
        let table = div().flex_1().min_h_0().child(grid.clone());
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(table)
                .children(note),
        )
    }
}

fn table_of(value: &Value) -> (Vec<Column>, Vec<Vec<Value>>, usize) {
    let items = items(value);
    let fields = Fields::of(items, MOST_COLUMNS);
    let rows = items.iter().map(|item| fields.row(item)).collect();
    (fields.columns(), rows, fields.count)
}

impl Focusable for Documents {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let made = match self.layout {
            Layout::Tree => None,
            Layout::Table => self.table.ready().map(|it| it.grid.focus_handle(cx)),
            Layout::Json => self.json.ready().map(|it| it.focus_handle(cx)),
        };
        made.unwrap_or_else(|| self.tree.focus_handle(cx))
    }
}

impl Render for Documents {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match (self.layout, &self.table, &self.json) {
            (Layout::Table, Made::NotYet, _) => self.make_table((window, cx)),
            (Layout::Json, _, Made::NotYet) => self.make_json(cx),
            (Layout::Tree | Layout::Table | Layout::Json, _, _) => {}
        }
        let content = match self.layout {
            Layout::Tree => Some(self.tree.clone().into_any_element()),
            Layout::Table => self.table(cx).map(IntoElement::into_any_element),
            Layout::Json => self
                .json
                .ready()
                .cloned()
                .map(IntoElement::into_any_element),
        };
        div().size_full().children(content)
    }
}
