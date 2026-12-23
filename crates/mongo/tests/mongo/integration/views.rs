use datawicket_core::{
    browse::{BrowseRequest, PageContent},
    catalog::{ObjectKind, ObjectRef},
    engine::{EngineError, Session},
};
use mongodb::bson::{Document, doc};

use super::{
    browse::request,
    catalog::object,
    on_each_version,
    server::{Access, Server, ready},
};
use crate::support::{direct, target};

on_each_version!(views_that_run_javascript);

/// Everything after `also_plain` leads to `runs`.
pub const VIEWS: &str = r#"
const run = { $function: { body: "function(total) { return total + 1 }", args: ["$total"], lang: "js" } };
const id = { localField: "_id", foreignField: "_id", as: "same" };
db.carts.insertMany([{ _id: 1, total: 5 }, { _id: 2, total: 7 }]);
db.createView("plain", "carts", [{ $match: { total: { $gt: 1 } } }]);
db.createView("also_plain", "plain", [{ $lookup: { from: "plain", ...id } }, { $unionWith: "missing" }]);
db.createView("runs", "carts", [{ $set: { more: run } }]);
db.createView("over", "runs", []);
db.createView("joined", "carts", [{ $lookup: { from: "over", ...id } }]);
db.createView("walked", "carts", [{ $graphLookup: {
  from: "over", startWith: "$_id", connectFromField: "_id", connectToField: "_id", as: "same",
} }]);
db.createView("united", "carts", [{ $unionWith: "over" }]);
db.createView("united_inside", "carts", [
  { $lookup: { from: "carts", pipeline: [{ $unionWith: { coll: "over" } }], as: "all" } },
]);
"#;

pub fn view(name: &str) -> ObjectRef {
    object(ObjectKind::View, ["activity", name])
}

pub fn page_of(view: ObjectRef) -> BrowseRequest {
    BrowseRequest {
        object: view,
        ..request("", 4)
    }
}

/// How often the server was given JavaScript to run.
pub async fn scripts_run(server: &Server) -> i64 {
    let admin = server.driver().await.database("admin");
    let status = admin.run_command(doc! { "serverStatus": 1 }).await.unwrap();
    let inside = |document: &Document, name: &str| document.get_document(name).unwrap().clone();
    let counted = ["metrics", "operatorCounters", "expressions"]
        .iter()
        .fold(status, |document, name| inside(&document, name));
    counted.get_i64("$function").unwrap()
}

async fn views_that_run_javascript(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(VIEWS).await;
    let session = &*ready(direct(target(vec![server.address().await])), None).await;
    let before = scripts_run(&server).await;

    for name in ["plain", "also_plain"] {
        let page = session.browse(&page_of(view(name))).await.unwrap();
        assert!(matches!(page.content, PageContent::Documents(found) if found.len() == 2));
        let detail = session.describe(&view(name)).await.unwrap();
        assert_eq!(detail.sampled_documents, Some(2));
        assert!(detail.fields.len() >= 2);
    }
    for name in [
        "runs",
        "over",
        "joined",
        "walked",
        "united",
        "united_inside",
    ] {
        stays_unread(session, name).await;
    }
    assert_eq!(scripts_run(&server).await, before);
}

async fn stays_unread(session: &dyn Session, name: &str) {
    let refused = session.browse(&page_of(view(name))).await;
    assert!(matches!(refused, Err(EngineError::Refused(_))), "{name}");
    // Before anything else has asked the server what it is. Whoever asks may have the kind wrong
    for kind in [ObjectKind::Collection, ObjectKind::View] {
        let asked = [object(kind, ["activity", name])];
        let known = session.completion_data(Some(&asked)).await.unwrap();
        assert_eq!(known.objects[0].fields, []);
    }
    let detail = session.describe(&view(name)).await.unwrap();
    assert_eq!((detail.fields, detail.sampled_documents), (vec![], None));
    assert!(session.definition(&view(name)).await.unwrap().is_some());
}
