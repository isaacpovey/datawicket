use std::ops::ControlFlow;

use tree_sitter::{Node, ParseOptions, ParseState, Parser, Tree};

use crate::{
    lexing::{gap_after, is_line_end, may_continue, starts_declaration},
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
    let agree = have_same_gaps(root, source)
        && statements
            .iter()
            .all(|statement| ends_for_certain(*statement, source));
    if !agree {
        return None;
    }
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
    writer.directives(directives);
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

/// Whether QuickJS finds each token where the parser does. They differ on what ends a line
/// and on `<!--` and `-->`, so one could take for a comment what the other runs.
fn have_same_gaps(root: Node, source: &str) -> bool {
    let mut cursor = root.walk();
    let mut end = 0;
    loop {
        let node = cursor.node();
        let is_skipped = node.is_extra() || node.kind() == "hash_bang_line";
        let is_token = node.child_count() == 0 || matches!(node.kind(), "string" | "regex");
        if is_token && !is_skipped {
            // Text in a template can start with what looks like white space or a comment
            let is_text = matches!(node.kind(), "string_fragment" | "escape_sequence");
            if !is_text && gap_after(source, end).end != node.start_byte() {
                return false;
            }
            end = node.end_byte();
        }
        if !is_token && !is_skipped && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return gap_after(source, end).end == source.len();
            }
        }
    }
}

/// Whether nothing after a statement could still belong to it.
fn ends_for_certain(statement: Node, source: &str) -> bool {
    let last = last_part(statement);
    let ends_itself = matches!(
        last.kind(),
        "statement_block"
            | "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "switch_statement"
            | "try_statement"
            | "do_statement"
            | "empty_statement"
    );
    if ends_itself || source[..statement.end_byte()].ends_with(';') {
        return true;
    }
    let gap = gap_after(source, statement.end_byte());
    let next = &source[gap.end..];
    next.is_empty() || (gap.ends_line && !may_continue(next))
}

/// The statement that a loop, a condition or a label ends with.
fn last_part(statement: Node) -> Node {
    let mut part = statement;
    while matches!(
        part.kind(),
        "if_statement"
            | "else_clause"
            | "for_statement"
            | "for_in_statement"
            | "while_statement"
            | "with_statement"
            | "labeled_statement"
    ) {
        let mut cursor = part.walk();
        let body = part
            .named_children(&mut cursor)
            .filter(|node| !node.is_extra())
            .last();
        let Some(body) = body else {
            break;
        };
        part = body;
    }
    part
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
    /// Reporting repeats the text, so one that spans lines is left out.
    fn directives(&mut self, directives: &[Node]) {
        let end = directives.last().map_or(0, Node::end_byte);
        directives
            .iter()
            .filter_map(|directive| directive.named_child(0))
            .filter(|text| !self.source[text.byte_range()].contains(is_line_end))
            .for_each(|text| self.after(end, text));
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
        // QuickJS always reads this as a declaration, whatever follows
        if starts_declaration(text) {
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
