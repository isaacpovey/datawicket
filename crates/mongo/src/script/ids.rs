use datawicket_core::value::Value;
use datawicket_js::HostCall;
use mongodb::bson::oid::ObjectId;

use crate::value::is_listed_first;

pub(super) const ID: &str = "_id";

/// Gives every new document of a call its id. The server would make one too, but does not say
/// which. This happens before anything else, so that whoever approves the call sees the ids.
pub(super) fn add_ids(call: &mut HostCall) {
    let Some(new) = call.arguments.first_mut() else {
        return;
    };
    match call.method {
        "insertOne" => add_id(new),
        "insertMany" => items(new).for_each(add_id),
        "bulkWrite" => items(new)
            .filter_map(|operation| field(operation, "insertOne"))
            .filter_map(|insert| field(insert, "document"))
            .for_each(add_id),
        _ => {}
    }
}

/// The id comes first, but for the names that every object lists before it. The server stores it
/// as the first field either way.
fn add_id(document: &mut Value) {
    if let Value::Document(fields) = document
        && !fields.iter().any(|(name, _)| name == ID)
    {
        let id = Value::ObjectId(ObjectId::new().bytes());
        let before = fields.iter().take_while(|(name, _)| is_listed_first(name));
        fields.insert(before.count(), (ID.to_owned(), id));
    }
}

fn items(value: &mut Value) -> impl Iterator<Item = &mut Value> {
    let items = if let Value::Array(items) = value {
        items.as_mut_slice()
    } else {
        &mut []
    };
    items.iter_mut()
}

fn field<'a>(value: &'a mut Value, name: &str) -> Option<&'a mut Value> {
    let Value::Document(fields) = value else {
        return None;
    };
    let mut fields = fields.iter_mut();
    fields.find_map(|(field, value)| (field == name).then_some(value))
}
