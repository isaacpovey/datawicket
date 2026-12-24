use std::sync::Arc;

use datawicket_core::{
    connection::{SignIn, Target},
    engine::{EngineError, Session},
};

use super::{
    catalog::{collection, field},
    on_each_version,
    server::{Access, Server, connect, with_password},
    views::{page_of, view},
};
use crate::support::{direct, target};

on_each_version!(users_with_few_rights);

const USERS: &str = r#"
const pwd = "correct horse/battery@";
const ids = Array.from({ length: 50 }, () => ObjectId());
db.users.insertMany(ids.map((_id) => ({ _id, name: "Ada" })));
db.carts.insertMany(ids.map((userId) => ({ userId, total: 1.5 })));
db.createCollection("rules", { validator: { a: 1 } });
db.createView("names", "users", [{ $project: { name: 1 } }]);
db.getSiblingDB("other").secrets.insertOne({});
const admin = db.getSiblingDB("admin");
admin.createUser({ user: "reader", pwd, roles: [{ role: "read", db: "activity" }] });
const only = (collection, actions) => ({ resource: { db: "activity", collection }, actions });
admin.createRole({ role: "finds", privileges: [only("users", ["find"]), only("names", ["find"])], roles: [] });
admin.createUser({ user: "finder", pwd, roles: ["finds"] });
admin.createRole({ role: "looks", privileges: [only("users", ["find"]), only("", ["listCollections"])], roles: [] });
admin.createUser({ user: "looker", pwd, roles: ["looks"] });
admin.createUser({ user: "nobody", pwd, roles: [] });
"#;

pub async fn signed_in(server: &Server, user: &str) -> Arc<dyn Session> {
    let mut connection = direct(Target {
        user: Some(user.to_owned()),
        ..target(vec![server.address().await])
    });
    connection.sign_in = SignIn::Password;
    connect(with_password(connection)).await.unwrap()
}

async fn listed(session: &dyn Session) -> Vec<String> {
    let catalog = session.catalog().await.unwrap();
    catalog.iter().map(|it| it.object.path.join(".")).collect()
}

async fn users_with_few_rights(version: &str) {
    let server = Server::start(version, Access::Password).await;
    server.script(USERS).await;

    reads_one_database(&*signed_in(&server, "reader").await).await;
    reads_one_collection(&*signed_in(&server, "finder").await).await;

    // May know that a collection is there, but not read it
    let looker = signed_in(&server, "looker").await;
    let catalog = listed(&*looker).await;
    assert!(catalog.contains(&"activity.users".to_owned()));
    let users = looker.describe(&collection("users")).await.unwrap();
    assert_eq!(users.fields.len(), 2);

    let nobody = signed_in(&server, "nobody").await;
    assert_eq!(listed(&*nobody).await, [""; 0]);
    let refused = nobody.describe(&collection("users")).await;
    assert!(matches!(refused, Err(EngineError::Query { .. })));
}

/// The role `read` has no `$indexStats`.
async fn reads_one_database(reader: &dyn Session) {
    assert_eq!(
        listed(reader).await,
        [
            "activity",
            "activity.carts",
            "activity.names",
            "activity.rules",
            "activity.users"
        ]
    );
    let carts = reader.describe(&collection("carts")).await.unwrap();
    assert_eq!(field(&carts, &["total"]).types[0].name, "double");
    assert_eq!(carts.relations.len(), 1);
    let indexes = carts.indexes.unwrap();
    assert_eq!(indexes.len(), 1);
    assert_eq!(indexes[0].scans, None);
    assert!(indexes[0].size_bytes > Some(0));

    let rules = reader.describe(&collection("rules")).await.unwrap();
    assert_eq!(rules.constraints.len(), 1);
    assert!(reader.definition(&view("names")).await.unwrap().is_some());
    assert_eq!(
        reader.describe(&view("names")).await.unwrap().fields.len(),
        2
    );
}

async fn reads_one_collection(finder: &dyn Session) {
    assert_eq!(
        listed(finder).await,
        ["activity", "activity.names", "activity.users"]
    );
    let users = finder.describe(&collection("users")).await.unwrap();
    assert_eq!(users.fields.len(), 2);
    assert_eq!(users.sampled_documents, Some(50));
    // Not that there are none
    assert_eq!(users.indexes, None);
    let catalog = finder.catalog().await.unwrap();
    assert_eq!(catalog[2].estimated_rows, Some(50));
    assert_eq!(catalog[2].size_bytes, None);

    let asked = [collection("carts"), collection("users")];
    let completion = finder.completion_data(Some(&asked)).await.unwrap();
    let fields: Vec<_> = completion
        .objects
        .iter()
        .map(|it| it.fields.len())
        .collect();
    assert_eq!(fields, [0, 2]);

    // Nobody can say what the view does without the right to list collections
    let names = finder.describe(&view("names")).await.unwrap();
    assert_eq!((names.fields, names.sampled_documents), (vec![], None));
    let refused = finder.browse(&page_of(view("names"))).await;
    assert!(matches!(refused, Err(EngineError::Refused(_))));
}
