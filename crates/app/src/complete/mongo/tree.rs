use std::{ops::Range, sync::LazyLock};

use tree_sitter::{Language, Parser, TreeCursor};

static JAVASCRIPT: LazyLock<Language> = LazyLock::new(|| tree_sitter_javascript::LANGUAGE.into());

/// Nobody nests a script this deep, and following one that does takes too long.
const MAX_DEPTH: usize = 200;

/// The syntax of a script, with quick ways up and down. Without anything deeper than
/// [`MAX_DEPTH`].
pub struct Tree<'a> {
    pub text: &'a str,
    /// Each one comes after its parent, and in the order of the text.
    nodes: Vec<Node>,
    pub has_errors: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(usize);

struct Node {
    /// As the grammar of tree-sitter calls it.
    kind: &'static str,
    field: Option<&'static str>,
    range: Range<usize>,
    parent: Option<Id>,
    children: Vec<Id>,
}

/// Moves to what comes after this in the text. `false` at the end.
fn goes_on(cursor: &mut TreeCursor<'_>, above: &mut Vec<Option<Id>>) -> bool {
    while !cursor.goto_next_sibling() {
        if !cursor.goto_parent() {
            return false;
        }
        above.pop();
    }
    true
}

impl<'a> Tree<'a> {
    pub fn parse(text: &'a str) -> Option<Self> {
        let mut parser = Parser::new();
        parser.set_language(&JAVASCRIPT).ok()?;
        let parsed = parser.parse(text, None)?;
        let mut tree = Self {
            text,
            nodes: vec![],
            has_errors: parsed.root_node().has_error(),
        };
        let mut cursor = parsed.walk();
        let mut above: Vec<Option<Id>> = vec![];
        loop {
            let parent = above.last().copied().flatten();
            let id = tree.keep(&cursor, parent);
            if above.len() < MAX_DEPTH && cursor.goto_first_child() {
                above.push(id.or(parent));
                continue;
            }
            if !goes_on(&mut cursor, &mut above) {
                return Some(tree);
            }
        }
    }

    /// `None` for a comment, a bracket and the like.
    fn keep(&mut self, cursor: &TreeCursor<'_>, parent: Option<Id>) -> Option<Id> {
        let node = cursor.node();
        let field = cursor.field_id();
        let field = field.and_then(|id| JAVASCRIPT.field_name_for_id(id.get()));
        if node.is_extra() && !node.is_error() || !node.is_named() && field.is_none() {
            return None;
        }
        let id = Id(self.nodes.len());
        self.nodes.push(Node {
            kind: JAVASCRIPT.node_kind_for_id(node.kind_id())?,
            field,
            range: node.byte_range(),
            parent,
            children: vec![],
        });
        if let Some(Id(parent)) = parent {
            self.nodes[parent].children.push(id);
        }
        Some(id)
    }

    pub fn ids(&self) -> impl Iterator<Item = Id> + use<> {
        (0..self.nodes.len()).map(Id)
    }

    pub fn kind(&self, id: Id) -> &'static str {
        self.nodes[id.0].kind
    }

    pub fn range(&self, id: Id) -> Range<usize> {
        self.nodes[id.0].range.clone()
    }

    pub fn source(&self, id: Id) -> &'a str {
        &self.text[self.range(id)]
    }

    pub fn parent(&self, id: Id) -> Option<Id> {
        self.nodes[id.0].parent
    }

    pub fn children(&self, id: Id) -> &[Id] {
        &self.nodes[id.0].children
    }

    pub fn child(&self, id: Id, field: &str) -> Option<Id> {
        let mut children = self.children(id).iter();
        children
            .find(|child| self.nodes[child.0].field == Some(field))
            .copied()
    }

    /// Whether this is what its parent has under that name.
    pub fn is_child(&self, id: Id, field: &str) -> bool {
        self.nodes[id.0].field == Some(field)
    }

    pub fn ancestors(&self, id: Id) -> impl Iterator<Item = Id> {
        std::iter::successors(self.parent(id), |id| self.parent(*id))
    }

    /// The innermost of those that start and end here.
    pub fn at(&self, range: &Range<usize>) -> Option<Id> {
        let position = self.nodes.iter().rposition(|node| node.range == *range);
        position.map(Id)
    }

    /// What a string holds. `None` when it is not a plain one.
    pub fn string(&self, id: Id) -> Option<&'a str> {
        let is_plain = match self.kind(id) {
            "string" => true,
            "template_string" => self
                .children(id)
                .iter()
                .all(|it| self.kind(*it) == "string_fragment"),
            _ => false,
        };
        let source = is_plain.then_some(self.source(id))?;
        let inside = source.get(1..source.len().checked_sub(1)?)?;
        (!inside.contains('\\')).then_some(inside)
    }

    /// The name of a field in an object. `None` when it takes running the script to know it.
    pub fn key(&self, id: Id) -> Option<&'a str> {
        match self.kind(id) {
            "pair" => self.key(self.child(id, "key")?),
            "property_identifier" | "shorthand_property_identifier" | "number" => {
                Some(self.source(id))
            }
            _ => self.string(id),
        }
    }

    /// The last value that an object has under a name.
    pub fn value(&self, object: Id, name: &str) -> Option<Id> {
        let mut fields = self.children(object).iter().rev();
        let field = fields.find(|field| self.key(**field) == Some(name))?;
        self.child(*field, "value")
    }
}
