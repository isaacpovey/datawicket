use std::collections::BTreeSet;

use async_trait::async_trait;
use datawicket_core::{
    engine::{Gate, Refusal},
    operation::{Operation, Risk, Trait},
};
use mongodb::bson::{Bson, Document};

const RUNS_JAVASCRIPT: [&str; 3] = ["$accumulator", "$function", "$where"];
/// Some of the server's own operators run JavaScript too.
const INTERNAL: &str = "$_internal";

/// `Session::browse` is not given a gate, and a filter can hold JavaScript for the server to run.
pub(crate) struct ReadsOnly;

#[async_trait]
impl Gate for ReadsOnly {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        match operation.risk {
            Risk::Read => Ok(()),
            Risk::Change | Risk::High => Err(Refusal::Denied),
        }
    }
}

pub(super) fn risk(filter: &Document) -> (Risk, BTreeSet<Trait>) {
    match runs_javascript(filter) {
        true => (Risk::Change, BTreeSet::from([Trait::HiddenEffects])),
        false => (Risk::Read, BTreeSet::new()),
    }
}

pub(in crate::catalog) fn runs_javascript(document: &Document) -> bool {
    document.iter().any(|(name, value)| {
        RUNS_JAVASCRIPT.contains(&name.as_str())
            || name.starts_with(INTERNAL)
            || holds_javascript(value)
    })
}

fn holds_javascript(value: &Bson) -> bool {
    let is_in = |items: &Vec<Bson>| items.iter().any(holds_javascript);
    value.as_document().is_some_and(runs_javascript) || value.as_array().is_some_and(is_in)
}

#[cfg(test)]
mod tests {
    use mongodb::bson::doc;

    use super::*;

    #[test]
    fn only_javascript_is_more_than_reading() {
        for filter in [
            doc! {},
            doc! { "status": "$where" },
            doc! { "where": 1, "a.$function": 1 },
            doc! { "$expr": { "$gt": ["$total", { "$sum": "$items.price" }] } },
            doc! { "$or": [{ "a": 1 }, { "b": { "$elemMatch": { "c": 1 } } }] },
        ] {
            assert_eq!(risk(&filter), (Risk::Read, BTreeSet::new()), "{filter}");
        }
        let run = || doc! { "body": "function() { return true }", "args": [], "lang": "js" };
        for filter in [
            doc! { "$where": "true" },
            doc! { "$and": [{ "a": 1 }, { "$or": [{ "$where": "true" }] }] },
            doc! { "a": { "$not": { "$where": "true" } } },
            doc! { "$expr": { "$function": run() } },
            doc! { "$expr": { "$gt": [1, { "$cond": [{ "$function": run() }, 1, 2] }] } },
            doc! { "$expr": { "$accumulator": {} } },
            doc! { "$expr": { "$_internalJsEmit": {} } },
        ] {
            let expected = (Risk::Change, BTreeSet::from([Trait::HiddenEffects]));
            assert_eq!(risk(&filter), expected, "{filter}");
        }
    }
}
