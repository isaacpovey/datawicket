use std::{collections::HashSet, ops::Range};

use tree_sitter::{Node, Parser};

/// What to show once a script has run.
///
/// The parser is not the one that runs the script, and the two can disagree. That can only
/// leave a value out or give it the wrong label.
#[derive(Default)]
pub(crate) struct Results {
    /// Where the names of top-level variables declared with a value are in the source.
    pub variables: Vec<Range<usize>>,
    pub last_expression: Option<Range<usize>>,
}

pub(crate) fn find_results(source: &str) -> Results {
    let mut parser = Parser::new();
    let language = parser.set_language(&tree_sitter_javascript::LANGUAGE.into());
    let Some(tree) = language.ok().and_then(|()| parser.parse(source, None)) else {
        return Results::default();
    };
    let root = tree.root_node();
    let mut cursor = root.walk();
    let statements: Vec<Node> = root
        .named_children(&mut cursor)
        .filter(|node| !node.is_extra() && node.kind() != "empty_statement")
        .collect();
    let mut seen = HashSet::new();
    Results {
        variables: statements
            .iter()
            .flat_map(|statement| declared_names(*statement))
            .filter(|name| seen.insert(&source[name.clone()]))
            .collect(),
        last_expression: statements.last().and_then(|last| expression(*last, source)),
    }
}

fn declared_names(statement: Node) -> Vec<Range<usize>> {
    if !matches!(
        statement.kind(),
        "lexical_declaration" | "variable_declaration"
    ) {
        return Vec::new();
    }
    let mut cursor = statement.walk();
    statement
        .named_children(&mut cursor)
        .filter(|node| node.child_by_field_name("value").is_some())
        .filter_map(|declarator| declarator.child_by_field_name("name"))
        .filter(|name| name.kind() == "identifier")
        .map(|name| name.byte_range())
        .collect()
}

fn expression(statement: Node, source: &str) -> Option<Range<usize>> {
    if statement.kind() != "expression_statement" {
        return None;
    }
    let mut cursor = statement.walk();
    let expression = statement
        .named_children(&mut cursor)
        .find(|node| !node.is_extra())?
        .byte_range();
    // A block, which this parser sometimes takes for an object
    let is_block = source[expression.clone()].starts_with('{');
    (!is_block).then_some(expression)
}
