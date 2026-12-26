use std::time::Duration;

use mongodb::bson::{Bson, Document, doc};

use super::{
    order::{Between, ByField, Equals, Nth, Order, Start, can_narrow},
    page::Answers,
};
use crate::{
    catalog::{
        error::{CatalogError, if_available},
        namespace::Namespace,
        read::{Command, Reader},
    },
    value::{to_bson, to_value},
};

/// In the order of the index, a filter that few documents match reads nearly all of them, one by
/// one. That can take ten times as long as sorting what it finds.
const FILTERED_LIMIT: Duration = Duration::from_secs(2);

const EDGE: &str = "edge";

/// Where the last part of a page starts.
enum Edge {
    At(Bson),
    /// All that is left fits.
    End,
    /// No index can be asked for this value.
    Unclear,
}

/// Reads one page.
#[derive(Clone, Copy)]
pub(super) struct PageReader<'a> {
    pub reader: Reader<'a>,
    pub namespace: &'a Namespace,
    pub filter: &'a Document,
    pub order: &'a Order,
    pub start: &'a Start,
    pub limit: usize,
}

impl PageReader<'_> {
    pub(super) async fn answers(self) -> Result<Answers, CatalogError> {
        if let Some(field) = self.order.by_indexable_field() {
            let reader = match self.filter.is_empty() {
                true => self.reader,
                false => self.reader.within(FILTERED_LIMIT),
            };
            let by_index = Self { reader, ..self }.by_index(field).await;
            if let Some(answers) = if_available(by_index)?.flatten() {
                return Ok(answers);
            }
        }
        let mut answers = Answers::up_to(self.limit, self.order);
        self.add(&mut answers, vec![]).await?;
        Ok(answers)
    }

    /// An index keeps equal values in no order that we can use. So the page is made of three
    /// parts: what is left of the last value, all values that fit as a whole, and the start of
    /// the one at the edge. `None` when no index helps.
    async fn by_index(self, field: &ByField) -> Result<Option<Answers>, CatalogError> {
        let last = self.start.after_key();
        let can_start = last.is_none_or(|(value, id)| can_narrow(value) && can_narrow(id));
        if !can_start || !self.has_index(field).await? {
            return Ok(None);
        }
        let mut answers = Answers::up_to(self.limit, self.order);
        if let Some((value, id)) = last {
            let rest = Equals {
                value,
                after_id: Some(id),
                limit: answers.room(),
            };
            self.add(&mut answers, field.equal_to(rest)).await?;
            if answers.has_more() {
                return Ok(Some(answers));
            }
        }
        let after = last.map(|(value, _)| value);
        let limit = answers.room();
        let edge = Nth {
            after,
            place: limit,
        };
        let edge = self.edge(field, edge).await?;
        let whole = |before| field.between(Between { after, before });
        let parts = match &edge {
            Edge::End => whole(None),
            Edge::At(value) => {
                let start = field.equal_to(Equals {
                    value,
                    after_id: None,
                    limit,
                });
                let start = doc! { "$unionWith": {
                    "coll": &self.namespace.collection,
                    "pipeline": self.filtered(start),
                } };
                whole(Some(value)).into_iter().chain([start]).collect()
            }
            Edge::Unclear => return Ok(None),
        };
        self.add(&mut answers, parts).await?;
        Ok(Some(answers))
    }

    /// Asks about the first document, because the answer repeats the question and a value can be
    /// large.
    async fn has_index(self, field: &ByField) -> Result<bool, CatalogError> {
        let first = Nth {
            after: None,
            place: 1,
        };
        let document = doc! {
            "explain": self.aggregate(field.nth(first), doc! {}),
            "verbosity": "queryPlanner",
        };
        let database = &self.namespace.database;
        let explained = self.reader.one(Command { database, document }).await?;
        let plan = explained
            .get_document("queryPlanner")
            .and_then(|planner| planner.get_document("winningPlan"));
        Ok(plan.is_ok_and(|plan| field.is_order_of(plan)))
    }

    /// The value that the page may have a part of. It comes from the server in the same way as
    /// the key of a page.
    async fn edge(self, field: &ByField, nth: Nth<'_>) -> Result<Edge, CatalogError> {
        let value = doc! { "$project": { "_id": 0, EDGE: field.sort_value() } };
        let nth = field.nth(nth).into_iter().chain([value]).collect();
        let document = self.aggregate(nth, doc! {});
        let database = &self.namespace.database;
        let found = self.reader.all(Command { database, document }).await?;
        let Some(found) = found.first() else {
            return Ok(Edge::End);
        };
        let value = found.get(EDGE).ok().flatten();
        let value = value.ok_or(CatalogError::Malformed)?;
        let value = to_value(value).and_then(|value| to_bson(&value)).ok();
        Ok(value.filter(can_narrow).map_or(Edge::Unclear, Edge::At))
    }

    /// Adds the first of what these stages find.
    async fn add(self, answers: &mut Answers, stages: Vec<Document>) -> Result<(), CatalogError> {
        let limit = answers.room();
        let sorted = self.order.stages(self.start.clone(), limit);
        let batch = if self.order.sends_keys() {
            2 * limit
        } else {
            limit
        };
        let document = self.aggregate(
            stages.into_iter().chain(sorted).collect(),
            doc! { "batchSize": batch },
        );
        let database = &self.namespace.database;
        let command = Command { database, document };
        self.reader
            .each(command, |answer| answers.take(answer))
            .await
    }

    fn aggregate(self, stages: Vec<Document>, cursor: Document) -> Document {
        doc! {
            "aggregate": &self.namespace.collection,
            "pipeline": self.filtered(stages),
            "cursor": cursor,
        }
    }

    fn filtered(self, stages: Vec<Document>) -> Vec<Document> {
        let filter = doc! { "$match": self.filter };
        [filter].into_iter().chain(stages).collect()
    }
}
