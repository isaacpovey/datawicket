use std::{collections::HashSet, ops::ControlFlow};

use tree_sitter::{Node, ParseOptions, ParseState, Parser, Tree};

use crate::session::Session;

/// What to show once a script has run.
///
/// The parser is not the one that runs the script, and the two can disagree. That can only
/// leave a value out or give it the wrong label.
#[derive(Default)]
pub(crate) struct Results<'a> {
    /// Names of top-level variables declared with a value.
    pub variables: Vec<&'a str>,
    pub last_expression: Option<Expression<'a>>,
}

pub(crate) struct Expression<'a> {
    pub text: &'a str,
    /// In bytes from the start of the source.
    pub start: usize,
}

/// Empty when `session` ends meanwhile.
pub(crate) fn find_results<'a>(source: &'a str, session: &Session) -> Results<'a> {
    let Some(tree) = parse(source, session) else {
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
            .flat_map(|statement| declared_names(*statement, source))
            .filter(|name| seen.insert(*name))
            .collect(),
        last_expression: statements.last().and_then(|last| expression(*last, source)),
    }
}

fn parse(source: &str, session: &Session) -> Option<Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_javascript::LANGUAGE.into())
        .ok()?;
    let mut stop_with_session = |_: &ParseState| match session.check() {
        Ok(()) => ControlFlow::Continue(()),
        Err(_stopped) => ControlFlow::Break(()),
    };
    let options = ParseOptions::new().progress_callback(&mut stop_with_session);
    let mut rest = |offset: usize, _| source.as_bytes().get(offset..).unwrap_or_default();
    parser.parse_with_options(&mut rest, None, Some(options))
}

fn declared_names<'a>(statement: Node, source: &'a str) -> Vec<&'a str> {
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
        .map(|name| &source[name.byte_range()])
        .collect()
}

fn expression<'a>(statement: Node, source: &'a str) -> Option<Expression<'a>> {
    if statement.kind() != "expression_statement" {
        return None;
    }
    let mut cursor = statement.walk();
    let expression = statement
        .named_children(&mut cursor)
        .find(|node| !node.is_extra())?;
    let text = &source[expression.byte_range()];
    // A block, which this parser sometimes takes for an object
    if text.starts_with('{') {
        return None;
    }
    Some(Expression {
        text,
        start: expression.start_byte(),
    })
}
