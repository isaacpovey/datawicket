use std::{
    slice::from_ref,
    sync::{Arc, Mutex},
};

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
    only_the_document_that_was_edited,
    only_the_document_that_was_shown,
    documents_nearly_too_large,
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
    let fields = fields(document);
    edit(RowChange::Insert { fields })
}

fn fields(document: Document) -> Vec<(String, Value)> {
    let Value::Document(fields) = value(document) else {
        unreachable!()
    };
    fields
}

fn delete(shown: Document) -> RowEdit {
    edit(RowChange::Delete {
        key: key(shown.get("_id").unwrap().clone()),
        before: fields(shown),
    })
}

fn replace(shown: Document, after: Document) -> RowEdit {
    edit(RowChange::Replace {
        key: key(shown.get("_id").unwrap().clone()),
        before: fields(shown),
        after: fields(after),
    })
}

fn open(id: i32) -> Document {
    doc! { "_id": id, "status": "open" }
}

fn open_carts() -> Vec<Document> {
    DOCUMENTS.map(open).to_vec()
}

fn conflict<T>(edit: usize) -> Result<T, EngineError> {
    Err(EngineError::EditConflict { edit })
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

    let edits = vec![
        close(1),
        delete(open(2)),
        insert(doc! { "_id": 4, "n": 1.0 }),
    ];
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
        vec![close(3), delete(open(2))],
        vec![close(3), close(9)],
    ];
    for edits in conflicts {
        assert_eq!(playground.save(edits).await, conflict(1));
        assert_eq!(playground.carts().await, saved);
    }
    let twice = playground
        .save(vec![close(3), insert(doc! { "_id": 4 })])
        .await;
    assert!(matches!(twice, Err(EngineError::Query { .. })), "{twice:?}");
    assert_eq!(playground.carts().await, saved);

    let request = EditRequest {
        edits: vec![close(3), delete(doc! { "_id": 4, "n": 1.0 })],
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
    assert_eq!(refused, conflict(0));
    other.commit_transaction().await.unwrap();
    let refused = playground.save(vec![close(3)]).await;
    assert_eq!(refused, conflict(0));
    let paid = doc! { "_id": 3, "status": "paid" };
    assert!(playground.carts().await.contains(&paid));
}

async fn saved_in_turn(version: &str) {
    let playground = Playground::start(version).await;
    playground.fill(open_carts()).await;

    let refused = playground.save(vec![close(9), close(1)]).await;
    assert_eq!(refused, conflict(0));
    assert_eq!(playground.carts().await, open_carts());

    let partly = |saved, error| {
        Err(EngineError::PartlySaved {
            saved,
            error: Box::new(error),
        })
    };
    let refused = playground.save(vec![close(1), close(9), close(2)]).await;
    assert_eq!(refused, partly(1, EngineError::EditConflict { edit: 1 }));
    let mut carts = open_carts();
    carts[0].insert("status", "closed");
    assert_eq!(playground.carts().await, carts);

    let request = EditRequest {
        edits: vec![delete(doc! { "_id": 1, "status": "closed" }), close(2)],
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
        assert_eq!(refused, conflict(0), "{path} {now}");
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
    for edit in [
        delete(doc! { "_id": "ID" }),
        set("ID", ("a", Bson::Null, 1.into())),
    ] {
        assert_eq!(playground.save(vec![edit]).await, conflict(0));
    }
    assert_eq!(playground.carts().await, [doc! { "_id": "id" }]);
}

/// A document as it was shown, and what it is by now.
fn changed_somewhere() -> Vec<(Document, Document)> {
    let symbol = |text: &str| Bson::Symbol(text.to_owned());
    vec![
        (doc! { "a": 1 }, doc! { "a": 2 }),
        (doc! { "a": 1 }, doc! { "a": 1.0 }),
        (doc! { "a": 1_i64 }, doc! { "a": 1.0 }),
        (doc! { "a": 1 }, doc! { "a": 1, "b": 2 }),
        (doc! { "a": 1 }, doc! { "a": 1, "b": null }),
        (doc! { "a": 1, "b": 2 }, doc! { "a": 1 }),
        (doc! { "a": 1, "b": 2 }, doc! { "b": 2, "a": 1 }),
        (doc! { "a": null }, doc! {}),
        (doc! { "a": null }, doc! { "a": Bson::Undefined }),
        (doc! { "a": "x" }, doc! { "a": "X" }),
        (doc! { "a": "x" }, doc! { "a": symbol("x") }),
        (doc! { "a": "$b", "b": 1 }, doc! { "a": 1, "b": 1 }),
        (doc! { "a": { "b": [1] } }, doc! { "a": { "b": [1.0] } }),
        (doc! { "a": { "b": [1] } }, doc! { "a": { "b": [1, 1] } }),
    ]
}

fn unusual_documents() -> Vec<Document> {
    let regex = mongodb::bson::Regex {
        pattern: "a/b".try_into().unwrap(),
        options: "i".try_into().unwrap(),
    };
    let price: mongodb::bson::Decimal128 = "1.50".parse().unwrap();
    vec![
        doc! {},
        doc! { "a": f64::NAN, "b": -0.0, "c": price, "d": regex },
        doc! { "a.b": 1, "": 2, "c d": { "$gt": [1, "$a"] } },
        doc! { "a": [[], {}, null, [1, 1.0, 1_i64]], "$gt": "$$ROOT" },
    ]
}

async fn only_the_document_that_was_shown(version: &str) {
    let playground = Playground::start(version).await;
    let collation = "db.createCollection('carts', { collation: { locale: 'en', strength: 1 } })";
    playground.run(collation).await.outcome.unwrap();
    let found = async || {
        let carts = playground.carts().await;
        Vec::from_iter(carts.iter().map(ToString::to_string))
    };

    for (shown, now) in changed_somewhere() {
        let (shown, now) = (with("id", shown), with("id", now));
        playground.fill([now.clone()]).await;
        let new = with("id", doc! { "new": 1 });
        for edit in [delete(shown.clone()), replace(shown.clone(), new)] {
            let refused = playground.save(vec![edit]).await;
            assert_eq!(refused, conflict(0), "{shown} {now}");
        }
        assert_eq!(found().await, [now.to_string()]);
    }
    for shown in unusual_documents() {
        let (shown, other) = (with("id", shown.clone()), with("other", shown));
        let after = with("id", doc! { "a": { "$inc": 1 }, "a.b": [1] });
        let kept = [after.to_string(), other.to_string()];
        for (edit, left) in [
            (replace(shown.clone(), after.clone()), &kept[..]),
            (delete(shown.clone()), &kept[1..]),
        ] {
            let both = [shown.clone(), other.clone()];
            playground.fill(both.clone()).await;
            let plan = playground.session.plan_edits(from_ref(&edit)).unwrap();
            playground.save(vec![edit]).await.unwrap();
            assert_eq!(found().await, left, "{shown}");

            playground.fill(both).await;
            playground.run(&plan[0].source).await.outcome.unwrap();
            assert_eq!(found().await, left, "{shown}");
        }
    }
    // MongoDB takes no such name at the top of a replacement
    let shown = with("id", doc! {});
    playground.fill([shown.clone()]).await;
    let after = with("id", doc! { "$set": { "a": 1 } });
    let refused = playground.save(vec![replace(shown.clone(), after)]).await;
    assert!(matches!(refused, Err(EngineError::Query { .. })));
    assert_eq!(playground.carts().await, [shown]);
}

/// The old document goes along, and both may be more than the server takes in one command.
async fn documents_nearly_too_large(version: &str) {
    let playground = Playground::start(version).await;
    let text = |megabytes: usize| "x".repeat(megabytes * 1024 * 1024);
    let cart = |megabytes| doc! { "_id": 1, "text": text(megabytes) };
    playground.fill([cart(15)]).await;
    let saved = playground.save(vec![replace(cart(15), cart(14))]).await;
    let left = match saved {
        Ok(()) => cart(14),
        Err(_) => cart(15),
    };
    assert!(playground.carts().await == [left.clone()]);
    playground.save(vec![delete(left)]).await.unwrap();
    assert!(playground.carts().await.is_empty());

    playground.fill([cart(7)]).await;
    let edits = vec![replace(cart(7), cart(8))];
    playground.save(edits).await.unwrap();
    assert!(playground.carts().await == [cart(8)]);
}
