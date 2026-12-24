use tree_sitter::{Node, Parser, Query, QueryCursor, StreamingIterator};

/// How many levels of the parsed script are searched. An ordinary one has a few dozen, and beyond
/// 32,767 the search takes minutes.
const DEEPEST: u32 = 1000;
const CALLS: &str = "(call_expression function: (member_expression) @method) @call";

/// `carts.drop()`, as it stands in a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoundCall<'a> {
    /// What comes before the method.
    pub object: &'a str,
    pub method: &'a str,
    pub text: &'a str,
}

/// The calls of these methods that a script names, in order.
///
/// Only for telling a person what a script is about. It can miss some, and finds others that never
/// run. [`crate::static_scan`] says whether there can be one at all.
pub fn find_calls<'a>(source: &'a str, method_names: &[&str]) -> Vec<FoundCall<'a>> {
    let language = tree_sitter_javascript::LANGUAGE.into();
    let mut parser = Parser::new();
    let parsed = parser.set_language(&language).ok();
    let tree = parsed.and_then(|()| parser.parse(source, None));
    let (Some(tree), Ok(query)) = (tree, Query::new(&language, CALLS)) else {
        return vec![];
    };
    let mut cursor = QueryCursor::new();
    cursor.set_max_start_depth(Some(DEEPEST));
    let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
    let mut calls = vec![];
    while let Some(found) = matches.next() {
        let nodes: Vec<Node> = found.captures().iter().map(|it| it.node).collect();
        let [call, function] = nodes.as_slice() else {
            continue;
        };
        let part = |name| Some(&source[function.child_by_field_name(name)?.byte_range()]);
        let (Some(object), Some(method)) = (part("object"), part("property")) else {
            continue;
        };
        if method_names.contains(&method) {
            calls.push(FoundCall {
                object,
                method,
                text: &source[call.byte_range()],
            });
        }
    }
    calls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_found_wherever_they_are() {
        let source = "const ids = shop.carts.find().map(it => it._id)
            // shop.users.drop()
            if (ids) { shop.carts.drop({ now: shop['old'].drop() }) }
            carts.drop; 'x.drop()'; drop()";
        let found: Vec<_> = find_calls(source, &["drop", "save"])
            .into_iter()
            .map(|call| (call.object, call.text))
            .collect();
        assert_eq!(
            found,
            [
                ("shop.carts", "shop.carts.drop({ now: shop['old'].drop() })"),
                ("shop['old']", "shop['old'].drop()"),
            ]
        );
        assert_eq!(find_calls("shop.carts.drop(", &["save"]), []);
    }

    #[test]
    fn calls_that_are_nested_too_deep_are_left_out() {
        let nested = |levels| "db.x.save(".repeat(levels) + &")".repeat(levels);
        let found = |levels| find_calls(&nested(levels), &["save"]).len();
        assert_eq!(found(100), 100);
        assert!(found(5000) < 1000);
    }
}
