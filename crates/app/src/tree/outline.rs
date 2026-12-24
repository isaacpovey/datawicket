use std::ops::Range;

use datawicket_core::value::Value;

/// Where a value is inside the one a tree shows: its place in each value around it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodePath(pub Vec<usize>);

impl NodePath {
    pub fn child(&self, position: usize) -> Self {
        Self(self.0.iter().copied().chain([position]).collect())
    }

    pub fn parent(&self) -> Option<Self> {
        let (_, around) = self.0.split_last()?;
        Some(Self(around.to_vec()))
    }
}

/// Which lines a tree has besides one for each value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notation {
    /// Has no line for the list around the documents.
    Tree,
    /// Has a line for the brace at the end of everything that is open.
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    /// Has nothing inside it.
    None,
    Closed,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Value(Fold),
    End,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub path: NodePath,
    pub kind: LineKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
}

/// Values are never nested deeper, so no more closing braces come in a row.
const MOST_ENDS: usize = 256;
const PAGE_LINES: usize = 20;

/// The nodes that are open, and nothing about the others. The lines in between are worked out
/// from their number, so a tree costs what is open and not what is loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outline {
    notation: Notation,
    root: Option<Opened>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Opened {
    children: usize,
    /// Everything below the node's own line.
    lines: usize,
    /// In order.
    open: Vec<OpenChild>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenChild {
    position: usize,
    /// Of the child itself, counted from the first child of the same node.
    line: usize,
    inside: Opened,
}

/// What happened to the documents in a list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moved {
    /// How many are gone from the start, before others were added there.
    pub dropped: usize,
    pub added: usize,
    /// Those that are others now, counted after that.
    pub changed: Vec<usize>,
    /// Where the one is that something is selected in, if it is still there.
    pub selected: Option<usize>,
}

/// A node with everything below it, to put into an outline.
pub struct Branch(Option<Opened>);

impl Branch {
    /// Looks at every value there is, so never call it on the UI thread.
    pub fn everything((value, notation): (&Value, Notation)) -> Self {
        Self(Opened::with_everything((value, notation)))
    }
}

impl OpenChild {
    /// Of everything below it, or its own.
    fn last_line(&self) -> usize {
        self.line + self.inside.lines
    }
}

pub enum Inside<'a> {
    Nothing,
    Items(&'a [Value]),
    Fields(&'a [(String, Value)]),
}

pub fn inside(value: &Value) -> Inside<'_> {
    match value {
        Value::Array(items) => Inside::Items(items),
        Value::Document(fields) => Inside::Fields(fields),
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Decimal(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::Json(_)
        | Value::ObjectId(_)
        | Value::Tagged { .. } => Inside::Nothing,
    }
}

pub fn child_count(value: &Value) -> usize {
    match inside(value) {
        Inside::Nothing => 0,
        Inside::Items(items) => items.len(),
        Inside::Fields(fields) => fields.len(),
    }
}

fn child(value: &Value, position: usize) -> Option<&Value> {
    match inside(value) {
        Inside::Nothing => None,
        Inside::Items(items) => items.get(position),
        Inside::Fields(fields) => fields.get(position).map(|(_, field)| field),
    }
}

pub fn value_at<'a>(root: &'a Value, path: &NodePath) -> Option<&'a Value> {
    path.0
        .iter()
        .try_fold(root, |value, position| child(value, *position))
}

impl Notation {
    fn end_lines(self) -> usize {
        match self {
            Self::Tree => 0,
            Self::Json => 1,
        }
    }
}

impl Opened {
    fn new((value, notation): (&Value, Notation)) -> Option<Self> {
        let children = child_count(value);
        (children > 0).then(|| Self {
            children,
            lines: children + notation.end_lines(),
            open: vec![],
        })
    }

    fn with_everything((value, notation): (&Value, Notation)) -> Option<Self> {
        let mut opened = Self::new((value, notation))?;
        for position in 0..opened.children {
            let inside =
                child(value, position).and_then(|inside| Self::with_everything((inside, notation)));
            opened.replace(position, inside);
        }
        Some(opened)
    }

    /// With the same nodes open as before, as far as they are still there.
    fn fitted_to(self, (value, notation): (&Value, Notation)) -> Option<Self> {
        let mut fitted = Self::new((value, notation))?;
        for OpenChild {
            position, inside, ..
        } in self.open
        {
            let inside =
                child(value, position).and_then(|child| inside.fitted_to((child, notation)));
            if inside.is_some() {
                fitted.replace(position, inside);
            }
        }
        Some(fitted)
    }

    fn get(&self, position: usize) -> Option<&Self> {
        let place = self
            .open
            .binary_search_by_key(&position, |it| it.position)
            .ok()?;
        Some(&self.open[place].inside)
    }

    /// Of a child, counted from the first one.
    fn line_of_child(&self, position: usize) -> usize {
        let place = self.open.partition_point(|it| it.position < position);
        match self.open[..place].last() {
            Some(above) => above.last_line() + position - above.position,
            None => position,
        }
    }

    fn replace(&mut self, position: usize, inside: Option<Self>) {
        let line = self.line_of_child(position);
        let place = self.open.partition_point(|it| it.position < position);
        let removed = match self.open.get(place) {
            Some(before) if before.position == position => self.open.remove(place).inside.lines,
            Some(_) | None => 0,
        };
        let Some(inside) = inside else {
            return self.move_from(place, (removed, 0));
        };
        let added = inside.lines;
        let child = OpenChild {
            position,
            line,
            inside,
        };
        self.open.insert(place, child);
        self.move_from(place + 1, (removed, added));
    }

    /// After the lines above this open child became others.
    fn move_from(&mut self, place: usize, (removed, added): (usize, usize)) {
        self.lines = self.lines - removed + added;
        for child in &mut self.open[place..] {
            child.line = child.line - removed + added;
        }
    }

    /// Does nothing below a node that is closed.
    fn replace_at(&mut self, path: &[usize], inside: Option<Self>) {
        match path {
            [] => {}
            [last] => self.replace(*last, inside),
            [first, rest @ ..] => {
                if let Ok(place) = self.open.binary_search_by_key(first, |it| it.position) {
                    let next = &mut self.open[place].inside;
                    let before = next.lines;
                    next.replace_at(rest, inside);
                    let after = next.lines;
                    self.move_from(place + 1, (before, after));
                }
            }
        }
    }

    /// Lines from this node's first child to the one at the path, or to the closed node around it.
    fn line_of(&self, path: &[usize]) -> usize {
        let [first, rest @ ..] = path else {
            return 0;
        };
        let line = self.line_of_child(*first);
        match self.get(*first) {
            Some(inside) if !rest.is_empty() => line + 1 + inside.line_of(rest),
            _ => line,
        }
    }

    fn visible(&self, path: &[usize]) -> usize {
        match path {
            [] => 0,
            [first, rest @ ..] => 1 + self.get(*first).map_or(0, |inside| inside.visible(rest)),
        }
    }
}

impl Outline {
    pub fn closed(notation: Notation) -> Self {
        Self {
            notation,
            root: None,
        }
    }

    /// Opens the document, or the first ones of a list.
    pub fn at_first((value, documents): (&Value, usize)) -> Self {
        let mut outline = Self::closed(Notation::Tree);
        let root = NodePath::default();
        outline.open(value, &root);
        if outline.has_root_line(value) {
            return outline;
        }
        for position in 0..documents.min(child_count(value)) {
            outline.open(value, &root.child(position));
        }
        outline
    }

    /// Looks at every value there is, so never call it on the UI thread for more than a document.
    pub fn everything((value, notation): (&Value, Notation)) -> Self {
        Self {
            notation,
            root: Branch::everything((value, notation)).0,
        }
    }

    /// A list of documents has no line of its own in a tree.
    fn has_root_line(&self, value: &Value) -> bool {
        match (self.notation, value) {
            (Notation::Tree, Value::Array(_)) => false,
            (Notation::Tree | Notation::Json, _) => true,
        }
    }

    pub fn has_line(&self, value: &Value, path: &NodePath) -> bool {
        !path.0.is_empty() || self.has_root_line(value)
    }

    pub fn notation(&self) -> Notation {
        self.notation
    }

    fn root_lines(&self, value: &Value) -> usize {
        usize::from(self.has_root_line(value))
    }

    pub fn line_count(&self, value: &Value) -> usize {
        self.root_lines(value) + self.root.as_ref().map_or(0, |root| root.lines)
    }

    fn opened(&self, path: &NodePath) -> Option<&Opened> {
        path.0
            .iter()
            .try_fold(self.root.as_ref()?, |opened, position| {
                opened.get(*position)
            })
    }

    pub fn fold(&self, value: &Value, path: &NodePath) -> Fold {
        match value_at(value, path).map(child_count) {
            None | Some(0) => Fold::None,
            Some(_) if self.opened(path).is_some() => Fold::Open,
            Some(_) => Fold::Closed,
        }
    }

    pub fn open(&mut self, value: &Value, path: &NodePath) {
        let inside = value_at(value, path).and_then(|inside| Opened::new((inside, self.notation)));
        self.replace(path, inside);
    }

    /// `value` is the list with what happened to it. New documents are open.
    pub fn follow(&mut self, value: &Value, moved: &Moved) {
        let notation = self.notation;
        let before = self.root.take().map(|root| root.open).unwrap_or_default();
        let Some(mut root) = Opened::new((value, notation)) else {
            return;
        };
        let document = |position| child(value, position);
        for position in 0..moved.added {
            let inside = document(position).and_then(|it| Opened::new((it, notation)));
            root.replace(position, inside);
        }
        for OpenChild {
            position, inside, ..
        } in before
        {
            let Some(kept) = position.checked_sub(moved.dropped) else {
                continue;
            };
            let position = kept + moved.added;
            let inside = match (document(position), moved.changed.contains(&position)) {
                (None, _) => None,
                (Some(_), false) => Some(inside),
                (Some(document), true) => inside.fitted_to((document, notation)),
            };
            if inside.is_some() {
                root.replace(position, inside);
            }
        }
        self.root = Some(root);
    }

    /// Does nothing below a node that is closed.
    pub fn put(&mut self, path: &NodePath, branch: Branch) {
        self.replace(path, branch.0);
    }

    pub fn close(&mut self, path: &NodePath) {
        self.replace(path, None);
    }

    fn replace(&mut self, path: &NodePath, inside: Option<Opened>) {
        match (path.0.as_slice(), &mut self.root) {
            ([], root) => *root = inside,
            (path, Some(root)) => root.replace_at(path, inside),
            (_, None) => {}
        }
    }

    /// The node itself, or the outermost closed one around it.
    pub fn visible(&self, path: &NodePath) -> NodePath {
        let length = self.root.as_ref().map_or(0, |root| root.visible(&path.0));
        NodePath(path.0[..length].to_vec())
    }

    pub fn line_of(&self, value: &Value, path: &NodePath) -> usize {
        match (path.0.as_slice(), &self.root) {
            ([], _) | (_, None) => 0,
            (path, Some(root)) => self.root_lines(value) + root.line_of(path),
        }
    }

    /// The value a step away, passing over lines that hold only a brace.
    pub fn stepped(&self, value: &Value, (from, step): (&NodePath, Step)) -> Option<NodePath> {
        let last = self.line_count(value).checked_sub(1)?;
        let line = self.line_of(value, from);
        let target = match step {
            Step::Up => line.saturating_sub(1),
            Step::Down => line + 1,
            Step::PageUp => line.saturating_sub(PAGE_LINES),
            Step::PageDown => line + PAGE_LINES,
            Step::First => 0,
            Step::Last => last,
        };
        let target = target.min(last);
        let is_value = |line: &Line| line.kind != LineKind::End;
        let at_or_above = || {
            let lines = self.lines(value, target.saturating_sub(MOST_ENDS)..target + 1);
            lines.into_iter().rfind(is_value)
        };
        let next = match step {
            Step::Down | Step::PageDown => {
                let lines = self.lines(value, target..target + MOST_ENDS);
                lines.into_iter().find(is_value).or_else(at_or_above)
            }
            Step::Up | Step::PageUp | Step::First | Step::Last => at_or_above(),
        };
        Some(next?.path)
    }

    /// The lines in this range, however many come before it.
    pub fn lines(&self, value: &Value, range: Range<usize>) -> Vec<Line> {
        let mut walk = Walk {
            value,
            outline: self,
            range,
            line: 0,
            path: NodePath::default(),
            lines: vec![],
        };
        if self.has_root_line(value) {
            walk.add(LineKind::Value(self.fold(value, &walk.path)));
        }
        if let Some(root) = &self.root {
            walk.below(root);
        }
        walk.lines
    }
}

struct Walk<'a> {
    value: &'a Value,
    outline: &'a Outline,
    range: Range<usize>,
    /// The next one.
    line: usize,
    path: NodePath,
    lines: Vec<Line>,
}

impl Walk<'_> {
    fn add(&mut self, kind: LineKind) {
        if self.range.contains(&self.line) {
            self.lines.push(Line {
                path: self.path.clone(),
                kind,
            });
        }
        self.line += 1;
    }

    fn below(&mut self, opened: &Opened) {
        if self.line >= self.range.end {
            return;
        }
        if self.line + opened.lines <= self.range.start {
            self.line += opened.lines;
            return;
        }
        let start = self.line;
        // What ends above the range is passed over without a look at each.
        let hidden = |it: &OpenChild| start + it.last_line() < self.range.start;
        let (above, open) = opened.open.split_at(opened.open.partition_point(hidden));
        let mut next = 0;
        if let Some(last) = above.last() {
            self.line = start + last.last_line() + 1;
            next = last.position + 1;
        }
        for OpenChild {
            position, inside, ..
        } in open
        {
            self.closed(next..*position);
            if self.line >= self.range.end {
                return;
            }
            self.path.0.push(*position);
            self.add(LineKind::Value(Fold::Open));
            self.below(inside);
            self.path.0.pop();
            next = position + 1;
        }
        self.closed(next..opened.children);
        match self.outline.notation {
            Notation::Tree => {}
            Notation::Json => self.add(LineKind::End),
        }
    }

    /// Children in a row that are not open.
    fn closed(&mut self, children: Range<usize>) {
        let lines = |to: usize| to.saturating_sub(self.line).min(children.len());
        let shown = lines(self.range.start)..lines(self.range.end);
        for position in children.clone().skip(shown.start).take(shown.len()) {
            let path = self.path.child(position);
            let fold = self.outline.fold(self.value, &path);
            self.lines.push(Line {
                path,
                kind: LineKind::Value(fold),
            });
        }
        self.line += children.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
        let fields = fields.into_iter();
        Value::Document(
            fields
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn cart(number: i32) -> Value {
        document([
            ("_id", Value::Int32(number)),
            (
                "items",
                Value::Array(vec![document([("sku", Value::Null)]), Value::Null]),
            ),
            ("notes", Value::Array(vec![])),
        ])
    }

    fn carts(count: i32) -> Value {
        Value::Array((0..count).map(cart).collect())
    }

    fn open_everything_below(outline: &mut Outline, value: &Value, path: &NodePath) {
        let inside = value_at(value, path).unwrap();
        outline.put(path, Branch::everything((inside, outline.notation())));
    }

    fn path(steps: &[usize]) -> NodePath {
        NodePath(steps.to_vec())
    }

    /// Each line as its path, with a mark for what is open, can be opened, or ends.
    fn shown(outline: &Outline, value: &Value) -> Vec<String> {
        written(outline.lines(value, 0..outline.line_count(value)))
    }

    fn written(lines: Vec<Line>) -> Vec<String> {
        lines
            .into_iter()
            .map(|line| {
                let steps: Vec<_> = line.path.0.iter().map(ToString::to_string).collect();
                let mark = match line.kind {
                    LineKind::Value(Fold::None) => "",
                    LineKind::Value(Fold::Closed) => ">",
                    LineKind::Value(Fold::Open) => "v",
                    LineKind::End => "}",
                };
                format!("{}{mark}", steps.join("."))
            })
            .collect()
    }

    #[test]
    fn the_first_three_documents_are_open() {
        let value = carts(5);
        let outline = Outline::at_first((&value, 3));
        assert_eq!(
            shown(&outline, &value),
            [
                "0v", "0.0", "0.1>", "0.2", "1v", "1.0", "1.1>", "1.2", "2v", "2.0", "2.1>", "2.2",
                "3>", "4>"
            ]
        );
    }

    #[test]
    fn a_result_that_is_not_a_list_has_a_line_of_its_own() {
        for (value, expected) in [
            (Value::Int32(5), vec![""]),
            (Value::Array(vec![]), vec![]),
            (cart(1), vec!["v", "0", "1>", "2"]),
        ] {
            assert_eq!(shown(&Outline::at_first((&value, 3)), &value), expected);
        }
    }

    #[test]
    fn nodes_open_close_and_open_with_everything_below() {
        let value = carts(2);
        let mut outline = Outline::at_first((&value, 0));
        assert_eq!(shown(&outline, &value), ["0>", "1>"]);

        outline.open(&value, &path(&[1]));
        outline.open(&value, &path(&[1, 1]));
        assert_eq!(
            shown(&outline, &value),
            ["0>", "1v", "1.0", "1.1v", "1.1.0>", "1.1.1", "1.2"]
        );

        outline.close(&path(&[1]));
        assert_eq!(shown(&outline, &value), ["0>", "1>"]);

        open_everything_below(&mut outline, &value, &path(&[0]));
        assert_eq!(
            shown(&outline, &value),
            [
                "0v", "0.0", "0.1v", "0.1.0v", "0.1.0.0", "0.1.1", "0.2", "1>"
            ]
        );
    }

    #[test]
    fn nothing_opens_inside_a_closed_node_or_a_plain_value() {
        let value = carts(1);
        let mut outline = Outline::at_first((&value, 0));
        outline.open(&value, &path(&[0, 1]));
        assert_eq!(shown(&outline, &value), ["0>"]);
        outline.open(&value, &path(&[0]));
        for plain in [&[0, 0][..], &[0, 2], &[0, 9]] {
            outline.open(&value, &path(plain));
        }
        assert_eq!(shown(&outline, &value), ["0v", "0.0", "0.1>", "0.2"]);
    }

    #[test]
    fn json_has_a_line_for_every_closing_brace() {
        let value = Value::Array(vec![cart(1)]);
        let outline = Outline::everything((&value, Notation::Json));
        assert_eq!(
            shown(&outline, &value),
            [
                "v", "0v", "0.0", "0.1v", "0.1.0v", "0.1.0.0", "0.1.0}", "0.1.1", "0.1}", "0.2",
                "0}", "}"
            ]
        );
    }

    #[test]
    fn steps_pass_over_lines_that_hold_only_a_brace() {
        let value = Value::Array(vec![cart(1), cart(2)]);
        let tree = Outline::at_first((&value, 1));
        let json = Outline::everything((&value, Notation::Json));
        for (outline, from, step, expected) in [
            (&tree, &[0][..], Step::Down, &[0, 0][..]),
            (&tree, &[0, 2], Step::Down, &[1]),
            (&tree, &[1], Step::Down, &[1]),
            (&tree, &[0], Step::Up, &[0]),
            (&tree, &[1], Step::First, &[0]),
            (&tree, &[0], Step::PageDown, &[1]),
            (&json, &[0, 1, 0, 0], Step::Down, &[0, 1, 1]),
            (&json, &[0, 1, 1], Step::Up, &[0, 1, 0, 0]),
            (&json, &[0, 2], Step::Down, &[1]),
            (&json, &[1, 2], Step::Down, &[1, 2]),
            (&json, &[], Step::Last, &[1, 2]),
        ] {
            assert_eq!(
                outline.stepped(&value, (&path(from), step)),
                Some(path(expected)),
                "{from:?} {step:?}"
            );
        }
        let nothing = Value::Array(vec![]);
        let outline = Outline::at_first((&nothing, 3));
        assert_eq!(outline.stepped(&nothing, (&path(&[]), Step::Down)), None);
    }

    #[test]
    fn any_part_of_the_lines_can_be_asked_for() {
        let value = carts(4);
        let mut outline = Outline::at_first((&value, 2));
        open_everything_below(&mut outline, &value, &path(&[2]));
        let json = Outline::everything((&value, Notation::Json));
        for outline in [outline, json] {
            let all = shown(&outline, &value);
            let ends = |start| (start..=all.len()).map(move |end| start..end);
            for part in (0..=all.len()).flat_map(ends) {
                let lines = written(outline.lines(&value, part.clone()));
                assert_eq!(lines, all[part.clone()], "{part:?}");
            }
        }
    }

    #[test]
    fn the_order_in_which_nodes_open_changes_nothing() {
        let value = carts(6);
        let everything = Outline::everything((&value, Notation::Tree));
        let mut outline = Outline::at_first((&value, 0));
        for position in [3, 0, 5, 1, 4, 2] {
            open_everything_below(&mut outline, &value, &path(&[position]));
        }
        assert_eq!(outline, everything);
        outline.close(&path(&[1, 1]));
        outline.close(&path(&[4]));
        outline.open(&value, &path(&[4]));
        for inside in [&[4, 1][..], &[1, 1], &[4, 1, 0], &[1, 1, 0]] {
            outline.open(&value, &path(inside));
        }
        assert_eq!(outline, everything);
    }

    #[test]
    fn a_node_is_found_on_its_line_or_on_the_closed_one_around_it() {
        let value = carts(4);
        let mut outline = Outline::at_first((&value, 2));
        open_everything_below(&mut outline, &value, &path(&[2]));
        for outline in [
            outline.clone(),
            Outline::everything((&value, Notation::Json)),
        ] {
            let lines = outline.lines(&value, 0..outline.line_count(&value));
            let nodes = lines.into_iter().enumerate();
            for (position, line) in nodes.filter(|(_, line)| line.kind != LineKind::End) {
                assert_eq!(outline.line_of(&value, &line.path), position);
                assert_eq!(outline.visible(&line.path), line.path);
            }
        }
        let inside = path(&[0, 1, 0, 0]);
        assert_eq!(outline.visible(&inside), path(&[0, 1]));
        assert_eq!(outline.line_of(&value, &inside), 2);
    }

    #[test]
    fn what_is_open_stays_open_when_documents_come_and_change() {
        let mut value = carts(3);
        let mut outline = Outline::closed(Notation::Tree);
        outline.open(&value, &path(&[]));
        open_everything_below(&mut outline, &value, &path(&[1]));
        let Value::Array(documents) = &mut value else {
            panic!("it is a list");
        };
        documents.insert(0, cart(9));
        documents.push(cart(4));
        documents[2] = document([("_id", Value::Int32(2)), ("items", Value::Null)]);
        let moved = Moved {
            dropped: 0,
            added: 1,
            changed: vec![2],
            selected: None,
        };
        outline.follow(&value, &moved);
        let expected = [
            "0v", "0.0", "0.1>", "0.2", "1>", "2v", "2.0", "2.1", "3>", "4>",
        ];
        assert_eq!(shown(&outline, &value), expected);

        // The new one is saved elsewhere, and the list starts with the others again.
        let Value::Array(documents) = &mut value else {
            panic!("it is a list");
        };
        documents.remove(0);
        let moved = Moved {
            dropped: 1,
            ..Moved::default()
        };
        outline.follow(&value, &moved);
        assert_eq!(
            shown(&outline, &value),
            ["0>", "1v", "1.0", "1.1", "2>", "3>"]
        );
    }
}
