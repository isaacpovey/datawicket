use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use datawicket_core::{
    edit::{FieldChange, RowChange, RowEdit},
    engine::{EditRequest, EngineError, Gate, Refusal},
    operation::{Operation, Risk},
    value::Value,
};
use mongodb::bson::{Bson, Document, bson, doc};

use super::{
    catalog::collection,
    on_each_version,
    script::{Playground, UpTo},
    server::{Access, Server},
};

on_each_version!(
    saved_together,
    saved_in_turn,
    only_the_document_that_was_edited
);

const DOCUMENTS: [i32; 3] = [1, 2, 3];

impl Playground {
    async fn save(&self, edits: Vec<RowEdit>) -> Result<(), EngineError> {
        let gate = UpTo::new(Risk::Change);
        self.session.apply_edits(EditRequest { edits, gate }).await
    }

    async fn fill(&self, documents: impl IntoIterator<Item = Document>) {
        let carts = self.driver.database("activity").collection("carts");
        carts.delete_many(doc! {}).await.unwrap();
        carts.insert_many(documents).await.unwrap();
    }

    async fn carts(&self) -> Vec<Document> {
        let carts = self.driver.database("activity").collection("carts");
        let mut found = carts.find(doc! {}).sort(doc! { "_id": 1 }).await.unwrap();
        let mut documents = vec![];
        while found.advance().await.unwrap() {
            documents.push(found.deserialize_current().unwrap());
        }
        documents
    }
}

fn edit(change: RowChange) -> RowEdit {
    RowEdit {
        object: collection("carts"),
        change,
    }
}

fn key(id: impl Into<Bson>) -> Vec<(String, Value)> {
    vec![("_id".to_owned(), value(id.into()))]
}

fn value(bson: impl Into<Bson>) -> Value {
    let holder = mongodb::bson::RawDocumentBuf::try_from(doc! { "value": bson.into() }).unwrap();
    datawicket_mongo::to_value(holder.get("value").unwrap().unwrap()).unwrap()
}

fn set(id: impl Into<Bson>, (path, before, after): (&str, Bson, Bson)) -> RowEdit {
    edit(RowChange::Update {
        key: key(id),
        fields: vec![FieldChange {
            path: path.split('/').map(str::to_owned).collect(),
            before: value(before),
            after: value(after),
        }],
    })
}

fn insert(document: Document) -> RowEdit {
    let Value::Document(fields) = value(document) else {
        unreachable!()
    };
    edit(RowChange::Insert { fields })
}

fn delete(id: impl Into<Bson>) -> RowEdit {
    edit(RowChange::Delete { key: key(id) })
}

fn open_carts() -> Vec<Document> {
    let cart = |id| doc! { "_id": id, "status": "open" };
    DOCUMENTS.map(cart).to_vec()
}

fn close(id: i32) -> RowEdit {
    set(id, ("status", "open".into(), "closed".into()))
}

/// Refuses the second operation it is asked about.
#[derive(Default)]
struct OnlyOne(Mutex<usize>);

#[async_trait]
impl Gate for OnlyOne {
    async fn admit(&self, _: &Operation) -> Result<(), Refusal> {
        let mut asked = self.0.lock().unwrap();
        *asked += 1;
        match *asked {
            1 => Ok(()),
            _ => Err(Refusal::Denied),
        }
    }
}

async fn saved_together(version: &str) {
    let server = Server::start(version, Access::ReplicaSet).await;
    let playground = Playground::on(server).await;
    playground.fill(open_carts()).await;

    let edits = vec![close(1), delete(2), insert(doc! { "_id": 4, "n": 1.0 })];
    playground.save(edits).await.unwrap();
    let saved = [
        doc! { "_id": 1, "status": "closed" },
        doc! { "_id": 3, "status": "open" },
        doc! { "_id": 4, "n": 1.0 },
    ];
    assert_eq!(playground.carts().await, saved);

    // Somebody else was first: nothing is saved
    let conflicts = [
        vec![close(3), close(1)],
        vec![close(3), delete(2)],
        vec![close(3), close(9)],
    ];
    for edits in conflicts {
        assert_eq!(playground.save(edits).await, Err(EngineError::EditConflict));
        assert_eq!(playground.carts().await, saved);
    }
    let twice = playground
        .save(vec![close(3), insert(doc! { "_id": 4 })])
        .await;
    assert!(matches!(twice, Err(EngineError::Query { .. })), "{twice:?}");
    assert_eq!(playground.carts().await, saved);

    let request = EditRequest {
        edits: vec![close(3), delete(4)],
        gate: Arc::<OnlyOne>::default(),
    };
    let refused = playground.session.apply_edits(request).await;
    assert_eq!(refused, Err(EngineError::Refused(Refusal::Denied)));
    assert_eq!(playground.carts().await, saved);

    while_somebody_else_saves(&playground).await;
}

async fn while_somebody_else_saves(playground: &Playground) {
    let mut other = playground.driver.start_session().await.unwrap();
    other.start_transaction().await.unwrap();
    let carts = playground
        .driver
        .database("activity")
        .collection::<Document>("carts");
    let paid = doc! { "$set": { "status": "paid" } };
    carts
        .update_one(doc! { "_id": 3 }, paid)
        .session(&mut other)
        .await
        .unwrap();

    let refused = playground.save(vec![close(3)]).await;
    assert_eq!(refused, Err(EngineError::EditConflict));
    other.commit_transaction().await.unwrap();
    let refused = playground.save(vec![close(3)]).await;
    assert_eq!(refused, Err(EngineError::EditConflict));
    let paid = doc! { "_id": 3, "status": "paid" };
    assert!(playground.carts().await.contains(&paid));
}

async fn saved_in_turn(version: &str) {
    let playground = Playground::start(version).await;
    playground.fill(open_carts()).await;

    let conflict = playground.save(vec![close(9), close(1)]).await;
    assert_eq!(conflict, Err(EngineError::EditConflict));
    assert_eq!(playground.carts().await, open_carts());

    let partly = |saved, error| {
        Err(EngineError::PartlySaved {
            saved,
            error: Box::new(error),
        })
    };
    let conflict = playground.save(vec![close(1), close(9), close(2)]).await;
    assert_eq!(conflict, partly(1, EngineError::EditConflict));
    let mut carts = open_carts();
    carts[0].insert("status", "closed");
    assert_eq!(playground.carts().await, carts);

    let request = EditRequest {
        edits: vec![delete(1), close(2)],
        gate: Arc::<OnlyOne>::default(),
    };
    let refused = playground.session.apply_edits(request).await;
    assert_eq!(refused, partly(1, EngineError::Refused(Refusal::Denied)));
    assert_eq!(playground.carts().await, carts[1..]);
}

/// The path of an edit, the value it starts from, and what the field holds by now.
fn changed_meanwhile() -> Vec<(&'static str, Bson, Document)> {
    vec![
        ("a", bson!("x"), doc! { "a": ["x"] }),
        ("a", bson!("x"), doc! { "a": "X" }),
        ("a", bson!(1), doc! { "a": 1.0 }),
        ("a", bson!(1), doc! { "a": 1_i64 }),
        ("a", bson!([1]), doc! { "a": [[1]] }),
        (
            "a",
            bson!({ "b": 1, "c": 2 }),
            doc! { "a": { "c": 2, "b": 1 } },
        ),
        ("a", bson!({ "b": 1 }), doc! { "a": { "b": 1, "c": 2 } }),
        ("a", Bson::Null, doc! { "a": 0 }),
        ("a", bson!("$b"), doc! { "a": 5, "b": 5 }),
        ("a/b", bson!(1), doc! { "a": [{ "b": 1 }] }),
        ("a/b", bson!(1), doc! { "a": { "b": 2 } }),
        ("a/0/b", bson!(1), doc! { "a": [{ "b": 2 }, { "b": 1 }] }),
        ("a/1", bson!(1), doc! { "a": [1] }),
        // Nothing can be put in there any more
        ("a/b", bson!(1), doc! { "a": 3 }),
        ("a/b", Bson::Null, doc! { "a": 3 }),
        ("a/b", Bson::Null, doc! { "a": null }),
        ("a/b", Bson::Null, doc! { "a": ["x"] }),
        ("a/0", Bson::Null, doc! { "a": 3 }),
        ("a/-1", bson!(3), doc! { "a": [3] }),
        ("a/b/c", Bson::Null, doc! { "a": { "b": 3 } }),
    ]
}

/// The path of an edit, the value that is there, and the document before and after that value
/// becomes `"new"`.
type Unchanged = (&'static str, Bson, Document, Document);

fn unchanged() -> Vec<Unchanged> {
    let regex = mongodb::bson::Regex {
        pattern: "a/b".try_into().unwrap(),
        options: "i".try_into().unwrap(),
    };
    let new = || doc! { "a": "new" };
    vec![
        (
            "a",
            bson!("$b"),
            doc! { "a": "$b", "b": 5 },
            doc! { "a": "new", "b": 5 },
        ),
        ("a", bson!({ "$gt": 1 }), doc! { "a": { "$gt": 1 } }, new()),
        ("a", Bson::Null, doc! { "a": null }, new()),
        ("a", Bson::Null, doc! {}, new()),
        ("a", bson!(f64::NAN), doc! { "a": f64::NAN }, new()),
        ("a", bson!([1, [2]]), doc! { "a": [1, [2]] }, new()),
        ("a", regex.clone().into(), doc! { "a": regex }, new()),
    ]
}

/// The same for a value inside another.
fn unchanged_inside() -> Vec<Unchanged> {
    vec![
        (
            "a/b",
            bson!(1),
            doc! { "a": { "c": 1, "b": 1 }, "b": 1 },
            doc! { "a": { "c": 1, "b": "new" }, "b": 1 },
        ),
        (
            "a/b",
            Bson::Null,
            doc! { "a": {} },
            doc! { "a": { "b": "new" } },
        ),
        ("a/b", Bson::Null, doc! {}, doc! { "a": { "b": "new" } }),
        (
            "a/1",
            Bson::Null,
            doc! { "a": [1] },
            doc! { "a": [1, "new"] },
        ),
        (
            "a/0/b",
            bson!(1),
            doc! { "a": [{ "b": 1 }, { "b": 1 }] },
            doc! { "a": [{ "b": "new" }, { "b": 1 }] },
        ),
        (
            "a/0",
            bson!(1),
            doc! { "a": { "0": 1 } },
            doc! { "a": { "0": "new" } },
        ),
        (
            "a/b c/d-e",
            bson!(1),
            doc! { "a": { "b c": { "d-e": 1 } } },
            doc! { "a": { "b c": { "d-e": "new" } } },
        ),
    ]
}

fn with(id: &str, document: Document) -> Document {
    let mut whole = doc! { "_id": id };
    whole.extend(document);
    whole
}

async fn only_the_document_that_was_edited(version: &str) {
    let playground = Playground::start(version).await;
    let with_id = |document| with("id", document);
    // Text is equal here whatever its case
    let collation = "db.createCollection('carts', { collation: { locale: 'en', strength: 1 } })";
    playground.run(collation).await.outcome.unwrap();

    for (path, before, now) in changed_meanwhile() {
        let now = with_id(now);
        playground.fill([now.clone()]).await;
        let refused = playground
            .save(vec![set("id", (path, before, "new".into()))])
            .await;
        assert_eq!(refused, Err(EngineError::EditConflict), "{path} {now}");
        assert_eq!(playground.carts().await, [now]);
    }
    for (path, before, now, after) in [unchanged(), unchanged_inside()].concat() {
        let both = [with_id(now.clone()), with("other", now.clone())];
        // As text, which has the order of the fields, and in which NaN is equal to itself
        let expected = [with_id(after), with("other", now.clone())].map(|it| it.to_string());
        let found = async || {
            let carts = playground.carts().await;
            Vec::from_iter(carts.iter().map(ToString::to_string))
        };
        playground.fill(both.clone()).await;
        let edit = set("id", (path, before, "new".into()));
        // What the save bar shows does the same
        let plan = playground
            .session
            .plan_edits(std::slice::from_ref(&edit))
            .unwrap();
        playground.save(vec![edit]).await.unwrap();
        assert_eq!(found().await, expected, "{path} {now}");

        playground.fill(both).await;
        playground.run(&plan[0].source).await.outcome.unwrap();
        assert_eq!(found().await, expected, "{path} {now}");
    }
    playground.fill([doc! { "_id": "id" }]).await;
    for edit in [delete("ID"), set("ID", ("a", Bson::Null, 1.into()))] {
        assert_eq!(
            playground.save(vec![edit]).await,
            Err(EngineError::EditConflict)
        );
    }
    assert_eq!(playground.carts().await, [doc! { "_id": "id" }]);
}
