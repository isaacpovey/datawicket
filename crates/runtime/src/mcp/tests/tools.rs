use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};

use crate::mcp::tools::{Call, all};

fn is_read(name: &'static str, arguments: &Value) -> bool {
    let mut call = CallToolRequestParams::new(name);
    call.arguments = arguments.as_object().cloned();
    Call::try_from(call).is_ok()
}

#[test]
fn arguments_are_what_the_tool_takes_or_refused() {
    let id = "018f3c6e-0000-7000-8000-000000000000";
    let query = |more: Value| {
        let mut query = json!({ "connection": "shop", "query": "select 1", "reason": "to test" });
        let more = more.as_object().unwrap().clone();
        query.as_object_mut().unwrap().extend(more);
        query
    };
    for (name, arguments, expected) in [
        ("list_connections", json!(null), true),
        ("list_connections", json!({ "connection": "shop" }), false),
        ("list_objects", json!({ "connection": "shop" }), true),
        ("list_objects", json!({}), false),
        ("describe_object", json!({ "connection": "shop" }), false),
        ("run_query", query(json!({})), true),
        ("run_query", query(json!({ "max_rows": 5 })), true),
        ("run_query", query(json!({ "max_rows": 0 })), false),
        ("run_query", query(json!({ "max_rows": -1 })), false),
        ("run_query", query(json!({ "reason": " \n" })), false),
        ("run_query", query(json!({ "limit": 5 })), false),
        ("get_result", json!({ "request_id": id }), true),
        ("get_result", json!({ "request_id": "1" }), false),
        ("drop_everything", json!({}), false),
    ] {
        assert_eq!(is_read(name, &arguments), expected, "{name} {arguments}");
    }
}

#[test]
fn every_tool_says_what_it_takes() {
    let tools = all();
    let names: Vec<_> = tools.iter().map(|tool| &*tool.name).collect();
    let expected = [
        "list_connections",
        "list_objects",
        "describe_object",
        "run_query",
        "get_result",
    ];
    assert_eq!(names, expected);
    for tool in &tools {
        let properties = tool.input_schema["properties"].as_object().unwrap();
        let required = tool.input_schema["required"].as_array().unwrap();
        assert!(tool.description.is_some());
        for name in required {
            assert!(properties.contains_key(name.as_str().unwrap()));
        }
        let changes_data = tool.name == "run_query";
        let annotations = tool.annotations.as_ref().unwrap();
        assert_eq!(annotations.read_only_hint, (!changes_data).then_some(true));
    }
}
