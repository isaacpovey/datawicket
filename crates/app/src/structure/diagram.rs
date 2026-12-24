use std::collections::HashSet;

use datawicket_core::catalog::{ObjectDetail, ObjectRef, Relation};
use gpui::{Pixels, SharedString, px};

use super::words::line;

/// More than these are counted instead of drawn.
const MOST_TABLES: usize = 12;
pub const HEADER_HEIGHT: Pixels = px(28.);
pub const ROW_HEIGHT: Pixels = px(20.);
/// Below the last row.
const PADDING: Pixels = px(4.);
const GAP: Pixels = px(28.);
/// Of the width of the diagram, so that one layout is right for every width.
pub const BOX_WIDTH: f32 = 0.41;

/// A table and the ones it is linked to, in two columns with the lines between them.
///
/// Every line stays in the gap between the columns, so that it never runs behind a box.
#[derive(Debug, Clone, PartialEq)]
pub struct Diagram {
    pub boxes: Vec<TableBox>,
    pub lines: Vec<Line>,
    pub height: Pixels,
    /// How many linked tables are not in it.
    pub left_out: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableBox {
    pub object: ObjectRef,
    pub name: SharedString,
    /// The columns that link it.
    pub keys: Vec<Key>,
    pub side: Side,
    pub top: Pixels,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    column: String,
    /// Several columns can look the same.
    pub shown: SharedString,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Goes from one key to a lane between the columns, along it, and from there to the other key.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub from: End,
    pub to: End,
    /// Of the width of the diagram.
    pub lane: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct End {
    pub side: Side,
    pub y: Pixels,
}

/// Two columns that a relation holds together, seen from the table in the middle.
struct Pair<'a> {
    here: &'a str,
    there: &'a str,
    table: &'a ObjectRef,
}

/// A table before it has a place.
struct Linked<'a> {
    object: &'a ObjectRef,
    keys: Vec<&'a str>,
}

impl Side {
    /// Where lines leave its boxes, as a share of the width.
    pub fn edge(self) -> f32 {
        match self {
            Self::Left => BOX_WIDTH,
            Self::Right => 1. - BOX_WIDTH,
        }
    }

    /// Where its boxes start, as a share of the width.
    pub fn start(self) -> f32 {
        match self {
            Self::Left => 0.,
            Self::Right => 1. - BOX_WIDTH,
        }
    }
}

impl Key {
    fn new(column: &str) -> Self {
        Self {
            column: column.to_owned(),
            shown: line(column),
        }
    }
}

impl TableBox {
    fn new((linked, own_schema): (Linked<'_>, &[String]), (side, top): (Side, Pixels)) -> Self {
        Self {
            name: line(name_from(own_schema, linked.object)),
            object: linked.object.clone(),
            keys: linked.keys.into_iter().map(Key::new).collect(),
            side,
            top,
        }
    }

    pub fn height(&self) -> Pixels {
        height(self.keys.len())
    }

    fn bottom(&self) -> Pixels {
        self.top + self.height()
    }

    fn end(&self, column: &str) -> Option<End> {
        let position = self.keys.iter().position(|it| it.column == column)?;
        Some(End {
            side: self.side,
            y: self.top + HEADER_HEIGHT + ROW_HEIGHT * position + ROW_HEIGHT / 2.,
        })
    }
}

fn height(keys: usize) -> Pixels {
    HEADER_HEIGHT + ROW_HEIGHT * keys + PADDING
}

/// `None` when nothing is linked to it.
pub fn diagram(detail: &ObjectDetail, relations: &[&Relation]) -> Option<Diagram> {
    let this = &detail.object;
    // The tables this one needs go above it.
    let (needs, needed_by): (Vec<&Relation>, Vec<&Relation>) =
        relations.iter().partition(|it| it.from == *this);
    let mut known = HashSet::from([this]);
    let mut above: Vec<_> = needs
        .iter()
        .map(|it| &it.to)
        .filter(|table| known.insert(table))
        .collect();
    let mut below: Vec<_> = needed_by
        .iter()
        .map(|it| &it.from)
        .filter(|table| known.insert(table))
        .collect();
    let all = above.len() + below.len();
    above.truncate(MOST_TABLES);
    below.truncate(MOST_TABLES - above.len());

    let drawn: HashSet<_> = [this]
        .into_iter()
        .chain(above.iter().chain(&below).copied())
        .collect();
    let pairs: Vec<_> = relations
        .iter()
        .flat_map(|it| pairs(it, this))
        .filter(|pair| drawn.contains(pair.table))
        .collect();
    let above: Vec<_> = above.into_iter().map(|it| linked(it, &pairs)).collect();
    let below: Vec<_> = below.into_iter().map(|it| linked(it, &pairs)).collect();
    let left_out = all - above.len() - below.len();
    let boxes = placed(this_table(detail, &pairs), (above, below));
    (!pairs.is_empty()).then(|| Diagram {
        lines: lines(&boxes, &pairs),
        height: lowest(&boxes),
        boxes,
        left_out,
    })
}

fn pairs<'a>(relation: &'a Relation, this: &ObjectRef) -> Vec<Pair<'a>> {
    let (here, there, table) = match relation.from == *this {
        true => (&relation.from_fields, &relation.to_fields, &relation.to),
        false => (&relation.to_fields, &relation.from_fields, &relation.from),
    };
    let columns = here.iter().zip(there);
    columns
        .map(|(here, there)| Pair { here, there, table })
        .collect()
}

fn linked<'a>(object: &'a ObjectRef, pairs: &[Pair<'a>]) -> Linked<'a> {
    let its = pairs.iter().filter(|pair| pair.table == object);
    let mut known = HashSet::new();
    Linked {
        object,
        keys: its
            .map(|pair| pair.there)
            .filter(|key| known.insert(*key))
            .collect(),
    }
}

/// With its keys in the order of its columns.
fn this_table<'a>(detail: &'a ObjectDetail, pairs: &[Pair<'_>]) -> Linked<'a> {
    let to_itself = pairs.iter().filter(|pair| *pair.table == detail.object);
    let keys: HashSet<_> = pairs
        .iter()
        .map(|pair| pair.here)
        .chain(to_itself.map(|pair| pair.there))
        .collect();
    let columns = detail.fields.iter().filter_map(|field| field.path.last());
    Linked {
        object: &detail.object,
        keys: columns
            .map(String::as_str)
            .filter(|name| keys.contains(name))
            .collect(),
    }
}

/// The table itself, with the ones it needs to its left. The others go wherever there is room
/// below.
fn placed(this: Linked<'_>, (above, below): (Vec<Linked<'_>>, Vec<Linked<'_>>)) -> Vec<TableBox> {
    let schema = schema(this.object);
    let height_of = |linked: &Linked<'_>| step(linked.keys.len());
    let above_height: Pixels = above.iter().map(height_of).sum();
    let in_the_middle = (above_height - height_of(&this)).max(px(0.)) / 2.;
    let mut left = px(0.);
    // Half a row lower than the left side, so that no two lines run at the same height.
    let mut right = ROW_HEIGHT / 2. + (in_the_middle / ROW_HEIGHT).floor() * ROW_HEIGHT;

    let mut put = |table: Linked<'_>, side: Option<Side>| {
        let shorter = match left <= right {
            true => Side::Left,
            false => Side::Right,
        };
        let side = side.unwrap_or(shorter);
        let next = match side {
            Side::Left => &mut left,
            Side::Right => &mut right,
        };
        let top = *next;
        *next += height_of(&table);
        TableBox::new((table, schema), (side, top))
    };
    let mut boxes = vec![put(this, Some(Side::Right))];
    boxes.extend(above.into_iter().map(|table| put(table, Some(Side::Left))));
    boxes.extend(below.into_iter().map(|table| put(table, None)));
    boxes
}

fn schema(object: &ObjectRef) -> &[String] {
    object.path.split_last().map_or(&[], |(_, schema)| schema)
}

/// Its schema and its name.
pub fn full_name(object: &ObjectRef) -> String {
    let start = object.path.len().saturating_sub(2);
    object.path[start..].join(".")
}

/// With its schema when that is another one.
fn name_from(own_schema: &[String], object: &ObjectRef) -> String {
    match object.path.as_slice() {
        [.., _, _] if schema(object) != own_schema => full_name(object),
        [.., name] => name.clone(),
        [] => String::new(),
    }
}

/// From one box to the next one below it. A whole number of rows, so that every row keeps to the
/// grid of its side.
fn step(keys: usize) -> Pixels {
    ((height(keys) + GAP) / ROW_HEIGHT).ceil() * ROW_HEIGHT
}

fn lowest(boxes: &[TableBox]) -> Pixels {
    boxes.iter().map(TableBox::bottom).fold(px(0.), Pixels::max)
}

/// Each key of the table itself has a lane, and the lines to it share that.
fn lines(boxes: &[TableBox], pairs: &[Pair<'_>]) -> Vec<Line> {
    let Some((this, _)) = boxes.split_first() else {
        return Vec::new();
    };
    let mut joined = Vec::new();
    for pair in pairs {
        let table = boxes.iter().find(|table| table.object == *pair.table);
        let there = table.and_then(|table| table.end(pair.there));
        let ends = this.end(pair.here).zip(there);
        joined.extend(ends.filter(|ends| !joined.contains(ends)));
    }
    let lanes = lanes(this, &joined);
    let lane = |from: End| lanes.iter().position(|key| *key == from).unwrap_or(0);
    joined
        .iter()
        .map(|(from, to)| Line {
            from: *from,
            to: *to,
            lane: at_lane(lane(*from), lanes.len()),
        })
        .collect()
}

/// The keys in the order of their lanes, from left to right.
///
/// Lines that go up from their keys end in the opposite order of the ones that go down. That way
/// each goes around the next one, and they do not cross.
fn lanes(this: &TableBox, joined: &[(End, End)]) -> Vec<End> {
    let keys = this.keys.iter().filter_map(|key| this.end(&key.column));
    let (mut up, down): (Vec<_>, Vec<_>) = keys.partition(|key| {
        let first = joined.iter().find(|(from, _)| from == key);
        first.is_some_and(|(from, to)| to.y < from.y)
    });
    up.reverse();
    down.into_iter().chain(up).collect()
}

fn at_lane(number: usize, lanes: usize) -> f32 {
    let share = |number: usize| u16::try_from(number + 1).map_or(1., f32::from);
    let gap = Side::Right.edge() - Side::Left.edge();
    Side::Left.edge() + gap * share(number) / share(lanes)
}
