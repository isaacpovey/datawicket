use gpui::VisualTestContext;
use serde_json::Value;

fn tree(cx: &mut VisualTestContext) -> Value {
    let tree = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
    serde_json::from_str(&tree).unwrap()
}

fn words(node: &Value) -> Option<String> {
    let said = &node["aria"];
    let words = said["value"].as_str().or_else(|| said["label"].as_str());
    words.map(str::to_owned)
}

fn read(tree: &Value, id: &str) -> Vec<String> {
    let node = &tree["nodes"][id];
    let children = node["children"].as_array().into_iter().flatten();
    let children = children.filter_map(Value::as_str);
    let inside = children.flat_map(|child| read(tree, child));
    words(node).into_iter().chain(inside).collect()
}

/// Everything that a screen reader gets, in its order.
pub fn said(cx: &mut VisualTestContext) -> Vec<String> {
    let tree = tree(cx);
    read(&tree, tree["root"].as_str().unwrap())
}

/// What it says the keyboard is on, in a list that has the keyboard as a whole.
pub fn pointed_at(cx: &mut VisualTestContext) -> Option<String> {
    let tree = tree(cx);
    let node = tree["active_descendant_focus"].as_str()?;
    words(&tree["nodes"][node])
}
