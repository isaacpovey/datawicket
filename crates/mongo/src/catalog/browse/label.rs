use async_trait::async_trait;
use datawicket_core::{
    engine::{Gate, Refusal},
    operation::{Operation, Risk},
};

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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use datawicket_core::operation::{Risk, Trait};
    use mongodb::bson::{Document, doc};

    use crate::script::{Label, filter_label};

    fn risk(filter: &Document) -> (Risk, BTreeSet<Trait>) {
        let Label { risk, traits, .. } = filter_label(filter);
        (risk, traits)
    }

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
        ] {
            let expected = (Risk::Change, BTreeSet::from([Trait::HiddenEffects]));
            assert_eq!(risk(&filter), expected, "{filter}");
        }
        // Runs JavaScript too, but only the server itself may use it
        let expected = (Risk::High, BTreeSet::from([Trait::NotUnderstood]));
        assert_eq!(
            risk(&doc! { "$expr": { "$_internalJsEmit": {} } }),
            expected
        );
    }
}
