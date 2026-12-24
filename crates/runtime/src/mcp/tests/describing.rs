use datawicket_core::{
    catalog::{Field, PathKind, TypeShare, ValueRange},
    connection::{Connection, Environment},
    engine::DatabaseChoice,
    value::Value,
};
use rmcp::model::CallToolResult;
use serde_json::json;

use super::visitor::{Reply, Visitor};
use crate::{
    broker::{
        Described, ObjectOf,
        tests::scene::{ALLOW, Scene},
    },
    connections::tests::world::eventually,
    mcp::{asking::Asking, listing::detail, room::MOST_BYTES},
};

fn field(name: &str) -> Field {
    Field {
        path: vec![name.to_owned()],
        path_kind: PathKind::OneField,
        types: vec![TypeShare {
            name: "text".to_owned(),
            share: 1.,
        }],
        nullable: false,
        default: None,
        in_primary_key: false,
        presence: 1.,
        mixed: None,
        examples: vec![Value::Text("Maria".to_owned())],
        range: Some(ValueRange {
            smallest: Value::Text("Anna".to_owned()),
            largest: Value::Text("Zoe".to_owned()),
        }),
        allowed_values: vec![],
        comment: None,
    }
}

fn shown(described: &Described) -> Reply {
    let answer = detail((described, DatabaseChoice::OnePerConnection)).unwrap();
    Reply::from(&serde_json::to_value(CallToolResult::from(answer)).unwrap())
}

impl Scene {
    async fn orders(&self) -> ObjectOf {
        let client = self.client();
        let asking = Asking::starts_now(&client);
        let object = asking.catalog(self.connection.id).await.unwrap().remove(0);
        ObjectOf {
            connection: self.connection.id,
            object: object.object,
        }
    }

    async fn becomes(&self, environment: Environment) {
        let connection = Connection {
            environment,
            ..self.connection.clone()
        };
        self.world.saved().update(connection).await.unwrap();
        // Changing the environment can change the levels too.
        self.set_levels(ALLOW).await;
    }
}

fn shows_data(reply: &Reply) -> bool {
    ["Maria", "Anna", "Zoe"].map(|value| reply.text.contains(value)) != [false; 3]
}

const ORDERS: &str = r#"{ "connection": "shop", "object": "orders" }"#;

async fn describes(agent: &mut Visitor) -> Reply {
    let orders = serde_json::from_str(ORDERS).unwrap();
    agent.calls(("describe_object", orders)).await
}

#[tokio::test]
async fn values_from_production_stay_in_the_app() {
    let scene = Scene::with(ALLOW).await;
    *scene.database.fields.lock().unwrap() = vec![field("name")];
    let mut agent = Visitor::connects(&scene).await;
    for (environment, expected) in [
        (Environment::Development, true),
        (Environment::Staging, true),
        (Environment::Production, false),
    ] {
        scene.becomes(environment).await;
        let reply = describes(&mut agent).await;
        assert_eq!(reply.data["fields"][0]["name"], "name", "{environment:?}");
        assert_eq!(shows_data(&reply), expected, "{environment:?}");
    }
}

#[tokio::test]
async fn a_connection_that_became_production_after_the_catalog_shows_no_values() {
    let scene = Scene::with(ALLOW).await;
    *scene.database.fields.lock().unwrap() = vec![field("name")];
    let orders = scene.orders().await;
    scene.becomes(Environment::Production).await;
    let client = scene.client();
    let described = Asking::starts_now(&client).describe(orders).await;
    let reply = shown(&described.unwrap());
    assert_eq!(reply.data["fields"][0]["name"], "name");
    assert!(!shows_data(&reply));
}

/// Whichever way it changes, the values can come from production.
#[tokio::test]
async fn nothing_is_described_when_the_connection_changes_meanwhile() {
    let (production, development) = (Environment::Production, Environment::Development);
    for (before, after) in [(development, production), (production, development)] {
        let scene = Scene::with(ALLOW).await;
        *scene.database.fields.lock().unwrap() = vec![field("name")];
        scene.becomes(before).await;
        let mut agent = Visitor::connects(&scene).await;
        assert!(!describes(&mut agent).await.is_error);
        let looked_up = || *scene.database.looked_up.lock().unwrap();
        let so_far = looked_up();

        let orders = serde_json::from_str(ORDERS).unwrap();
        scene.database.describes.send_replace(false);
        agent.starts(("describe_object", orders)).await;
        // One for the catalog, and one for this.
        eventually(|| looked_up() == so_far + 2).await;
        scene.becomes(after).await;
        scene.database.describes.send_replace(true);
        let answer = agent.reads().await.unwrap();
        let reply = Reply::from(&answer["result"]);
        assert!(reply.is_error, "{after:?}");
        assert!(!shows_data(&reply), "{after:?}");
    }
}

#[tokio::test]
async fn unknown_indexes_are_not_shown_as_none() {
    let scene = Scene::with(ALLOW).await;
    let orders = scene.orders().await;
    let client = scene.client();
    let described = Asking::starts_now(&client).describe(orders).await;
    let mut described = described.unwrap();
    let none = shown(&described);
    described.detail.indexes = None;
    let unknown = shown(&described);
    assert_eq!(none.data["indexes"], json!([]));
    assert!(unknown.data.get("indexes").is_none());
    assert_ne!(unknown.words(), none.words());
}

/// A server knows no field with a `*` for a name.
#[tokio::test]
async fn names_that_differ_in_each_document_are_marked() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let mut words = vec![];
    for (path_kind, mark) in [
        (PathKind::OneField, None),
        (PathKind::MergedNames, Some(&json!(true))),
    ] {
        let price = Field {
            path_kind,
            ..field("*")
        };
        *scene.database.fields.lock().unwrap() = vec![price];
        let reply = describes(&mut agent).await;
        assert_eq!(reply.data["fields"][0].get("names_differ"), mark);
        words.push(reply.words().to_owned());
    }
    assert_ne!(words[0], words[1]);
}

#[tokio::test]
async fn long_comments_are_cut_and_the_rest_is_shown() {
    let scene = Scene::with(ALLOW).await;
    let long = "\u{1}é".repeat(1_000_000);
    *scene.database.comment.lock().unwrap() = Some(long.clone());
    let fields = ["a", "b"].map(|name| Field {
        comment: Some(long.clone()),
        ..field(name)
    });
    *scene.database.fields.lock().unwrap() = fields.into();
    let mut agent = Visitor::connects(&scene).await;
    let reply = describes(&mut agent).await;
    assert!(reply.text.len() < MOST_BYTES);
    let comment = reply.data["comment"].as_str().unwrap();
    assert!(comment.len() > 1000);
    assert!(comment.ends_with('…'));
    assert_eq!(reply.data["fields"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_table_with_too_many_fields_says_that_some_are_left_out() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let whole = describes(&mut agent).await;
    let fields = (0..5000).map(|index| field(&format!("field_{index}")));
    *scene.database.fields.lock().unwrap() = fields.collect();
    let part = describes(&mut agent).await;
    assert!(part.text.len() < MOST_BYTES + 1000);
    let shown = part.data["fields"].as_array().unwrap().len();
    assert!((100..5000).contains(&shown), "{shown}");
    assert_ne!(part.words(), whole.words());
}

#[tokio::test]
async fn a_hundred_objects_are_listed_and_the_others_counted() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let mut words = vec![];
    for (tables, shown, more) in [(100, 100, None), (101, 100, Some(1)), (350, 100, Some(250))] {
        *scene.database.tables.lock().unwrap() =
            (0..tables).map(|index| format!("t{index}")).collect();
        let reply = agent
            .calls(("list_objects", json!({ "connection": "shop" })))
            .await;
        assert_eq!(reply.data["objects"].as_array().unwrap().len(), shown);
        assert_eq!(
            reply.data.get("more"),
            more.map(|more: i32| json!(more)).as_ref()
        );
        words.push(reply.words().to_owned());
    }
    assert_ne!(words[0], words[1]);
    let search = json!({ "connection": "shop", "search": "t34" });
    let found = agent.calls(("list_objects", search)).await;
    assert_eq!(found.data["objects"].as_array().unwrap().len(), 11);
    assert_ne!(found.words(), words[0]);
}
