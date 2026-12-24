use std::collections::{HashMap, HashSet};

use super::tree::{Id, Tree};

/// Where the names in a script get their values.
pub struct Names<'a> {
    /// By where they can be used.
    scopes: HashMap<Id, HashMap<&'a str, Given>>,
    /// Those that change later on.
    changed: HashSet<&'a str>,
}

/// What gives a name its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    Value(Id),
    /// Each item of this, in turn.
    ItemOf(Id),
    /// The first argument of this function.
    ArgumentOf(Id),
    /// Something that is not followed.
    Unknown,
}

impl<'a> Names<'a> {
    pub fn find(tree: &Tree<'a>) -> Self {
        let mut names = Self {
            scopes: HashMap::new(),
            changed: HashSet::new(),
        };
        for id in tree.ids() {
            names.read(tree, id);
        }
        names
    }

    fn read(&mut self, tree: &Tree<'a>, id: Id) {
        match tree.kind(id) {
            "variable_declarator" => {
                let given = tree.child(id, "value").map_or(Given::Unknown, Given::Value);
                self.declare(tree, (tree.child(id, "name"), given));
            }
            "for_in_statement" => {
                let is_of = tree
                    .child(id, "operator")
                    .is_some_and(|operator| tree.source(operator) == "of");
                let items = tree.child(id, "right").filter(|_| is_of);
                let given = items.map_or(Given::Unknown, Given::ItemOf);
                match tree.child(id, "kind") {
                    Some(_) => self.declare(tree, (tree.child(id, "left"), given)),
                    None => self.change(tree, tree.child(id, "left")),
                }
            }
            "arrow_function"
            | "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition" => {
                let parameters = tree.child(id, "parameters");
                let parameters = parameters.map_or(&[][..], |it| tree.children(it));
                let single = tree.child(id, "parameter");
                for (position, name) in single.iter().chain(parameters).enumerate() {
                    let given = match position {
                        0 => Given::ArgumentOf(id),
                        _ => Given::Unknown,
                    };
                    self.declare(tree, (Some(*name), given));
                }
            }
            "catch_clause" => {
                self.declare(tree, (tree.child(id, "parameter"), Given::Unknown));
            }
            "assignment_expression" | "augmented_assignment_expression" => {
                self.change(tree, tree.child(id, "left"));
            }
            "update_expression" => self.change(tree, tree.child(id, "argument")),
            _ => {}
        }
    }

    /// Every name in a pattern such as `{ plan }` is there, but nothing is known about it.
    fn declare(&mut self, tree: &Tree<'a>, (pattern, given): (Option<Id>, Given)) {
        let Some(pattern) = pattern else {
            return;
        };
        let scope = tree.ancestors(pattern).find(|it| is_scope(tree.kind(*it)));
        let Some(scope) = scope else {
            return;
        };
        let names = self.scopes.entry(scope).or_default();
        if tree.kind(pattern) == "identifier" {
            let known = names.insert(tree.source(pattern), given);
            if known.is_some() {
                names.insert(tree.source(pattern), Given::Unknown);
            }
            return;
        }
        for name in names_in(tree, pattern) {
            names.insert(name, Given::Unknown);
        }
    }

    fn change(&mut self, tree: &Tree<'a>, target: Option<Id>) {
        if let Some(target) = target {
            self.changed.extend(names_in(tree, target));
        }
    }

    /// Whether a name gets another value later on.
    pub fn is_changed(&self, name: &str) -> bool {
        self.changed.contains(name)
    }

    /// `None` for a name that the script does not declare, such as `db`.
    pub fn given(&self, tree: &Tree<'a>, id: Id) -> Option<Given> {
        let name = tree.source(id);
        let mut scopes = tree.ancestors(id).filter_map(|it| self.scopes.get(&it));
        let given = scopes.find_map(|names| names.get(name)).copied()?;
        let is_before = match given {
            Given::Value(from) | Given::ItemOf(from) => {
                tree.range(from).end <= tree.range(id).start
            }
            Given::ArgumentOf(_) => true,
            Given::Unknown => false,
        };
        match is_before && !self.is_changed(name) {
            true => Some(given),
            false => Some(Given::Unknown),
        }
    }
}

fn is_scope(kind: &str) -> bool {
    matches!(
        kind,
        "program"
            | "statement_block"
            | "for_statement"
            | "for_in_statement"
            | "switch_body"
            | "catch_clause"
            | "arrow_function"
            | "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
            | "class_body"
    )
}

/// Not the ones that only lead to what changes, such as `user` in `user.plan`.
fn names_in<'a>(tree: &Tree<'a>, pattern: Id) -> Vec<&'a str> {
    let mut left = vec![pattern];
    let mut names = vec![];
    while let Some(id) = left.pop() {
        match tree.kind(id) {
            "identifier" | "shorthand_property_identifier_pattern" => names.push(tree.source(id)),
            "member_expression" | "subscript_expression" => {}
            _ => left.extend(tree.children(id)),
        }
    }
    names
}
