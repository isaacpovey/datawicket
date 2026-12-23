use std::ops::ControlFlow;

use tree_sitter::{Node, ParseOptions, ParseState, Parser, Tree};

use crate::{
    session::Session,
    show::shorten,
    source_map::{Insertion, Rewritten},
};

const LABEL_LIMIT_CHARS: usize = 40;

/// A script changed to report the value of each top-level statement.
pub(crate) struct Captured<'a> {
    pub script: Rewritten<'a>,
    pub captures: Vec<Capture>,
}

pub(crate) struct Capture {
    pub label: String,
    /// Whether this is an expression that ends the script.
    pub is_last_expression: bool,
}

/// Wraps top-level expressions, and follows top-level declarations, with a call to
/// `capture(index, value)`. `None` when the statements cannot be told apart for certain.
///
/// The parser is not the one that runs the script. Where the two could disagree the source
/// is left alone or refused, so that adding a call never changes what a script means.
pub(crate) fn capture_statements<'a>(
    source: &'a str,
    capture: &str,
    session: &Session,
) -> Option<Captured<'a>> {
    let tree = parse(source, session)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut cursor = root.walk();
    let statements: Vec<Node> = root
        .named_children(&mut cursor)
        .filter(|node| !node.is_extra() && node.kind() != "empty_statement")
        .collect();
    let mut writer = Writer {
        source,
        capture,
        end: statements.last().map_or(0, Node::end_byte),
        captures: Vec::new(),
        insertions: Vec::new(),
    };
    let is_directive = |statement: &&Node| is_directive(**statement);
    let directives = statements.iter().take_while(is_directive).count();
    let (directives, rest) = statements.split_at(directives);
    writer.directives(directives)?;
    for statement in rest {
        writer.statement(*statement)?;
    }
    Some(Captured {
        script: Rewritten::new(source, writer.insertions),
        captures: writer.captures,
    })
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

/// A string on its own at the top, such as `"use strict"`. Wrapping it would switch it off.
fn is_directive(statement: Node) -> bool {
    statement.kind() == "expression_statement"
        && statement
            .named_child(0)
            .is_some_and(|expression| expression.kind() == "string")
}

struct Writer<'a> {
    source: &'a str,
    capture: &'a str,
    /// Where the last statement ends.
    end: usize,
    captures: Vec<Capture>,
    insertions: Vec<Insertion>,
}

impl Writer<'_> {
    /// Reports them after the last one, since they must come before any other statement.
    fn directives(&mut self, directives: &[Node]) -> Option<()> {
        let end = directives.last().map_or(0, Node::end_byte);
        for directive in directives {
            self.after(end, directive.named_child(0)?);
        }
        Some(())
    }

    fn statement(&mut self, statement: Node) -> Option<()> {
        match statement.kind() {
            "expression_statement" => self.expression(statement),
            "lexical_declaration" | "variable_declaration" => {
                self.declaration(statement);
                Some(())
            }
            _ => Some(()),
        }
    }

    fn expression(&mut self, statement: Node) -> Option<()> {
        let mut cursor = statement.walk();
        let expression = statement
            .named_children(&mut cursor)
            .find(|node| !node.is_extra())?;
        let text = &self.source[expression.byte_range()];
        // The start of a declaration that continues on the next line
        if text == "let" {
            return None;
        }
        // A block, which this parser sometimes takes for an object
        if text.starts_with('{') {
            return Some(());
        }
        let index = self.captures.len();
        self.captures.push(Capture {
            label: label(text),
            is_last_expression: statement.end_byte() == self.end,
        });
        let capture = self.capture;
        self.insert(expression.start_byte(), format!("{capture}({index},("));
        self.insert(expression.end_byte(), "));".to_owned());
        Some(())
    }

    fn declaration(&mut self, declaration: Node) {
        let mut cursor = declaration.walk();
        let declarators: Vec<Node> = declaration
            .named_children(&mut cursor)
            .filter(|node| node.kind() == "variable_declarator")
            .collect();
        let Some(end) = declarators.last().map(Node::end_byte) else {
            return;
        };
        declarators
            .iter()
            .filter(|declarator| declarator.child_by_field_name("value").is_some())
            .filter_map(|declarator| declarator.child_by_field_name("name"))
            .filter(|name| name.kind() == "identifier")
            .for_each(|name| self.after(end, name));
    }

    fn after(&mut self, end: usize, expression: Node) {
        let text = &self.source[expression.byte_range()];
        let index = self.captures.len();
        self.captures.push(Capture {
            label: label(text),
            is_last_expression: false,
        });
        let call = format!(";{}({index},({text}));", self.capture);
        self.insert(end, call);
    }

    fn insert(&mut self, at: usize, text: String) {
        self.insertions.push(Insertion { at, text });
    }
}

/// One line of source. Characters that cannot be seen are written as escapes, so that a
/// label cannot hide part of what ran.
fn label(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let visible: String = words
        .join(" ")
        .chars()
        .map(|c| match c {
            '"' | '\'' | '\\' => c.to_string(),
            _ => c.escape_debug().to_string(),
        })
        .collect();
    shorten(&visible, LABEL_LIMIT_CHARS)
}
