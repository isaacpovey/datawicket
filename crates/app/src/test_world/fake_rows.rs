//! Rows that a fake server gives, filters and changes.

use std::sync::Mutex;

use datawicket_core::{
    browse::{BrowseRequest, FilterRequest, Page, PageContent, PageKey, Sort, Test},
    edit::{RowChange, RowEdit},
    engine::{Column, EditRequest, EngineError},
    operation::{Operation, Risk},
    value::Value,
};
use tokio::sync::watch;

#[derive(Default)]
pub struct FakeRows {
    /// `None` when it has documents.
    pub columns: Mutex<Option<Vec<Column>>>,
    /// The first value tells one from the others. For a document that is its first field.
    pub rows: Mutex<Vec<Vec<Value>>>,
    pub asked: Mutex<Vec<BrowseRequest>>,
    pub counted: Mutex<Vec<Option<String>>>,
    /// While it is set, rows stay on their way.
    pub holds: watch::Sender<bool>,
    /// The questions that are answered all the same, by their place in `asked`.
    released: Mutex<Vec<usize>>,
    /// While it is set, counts stay on their way.
    pub holds_counts: watch::Sender<bool>,
    /// While it is set, changes stay on their way.
    pub holds_saves: watch::Sender<bool>,
    /// Why the next question fails.
    pub refuses: Mutex<Option<EngineError>>,
    /// What the next save comes to instead of changing anything.
    pub refuses_save: Mutex<Option<EngineError>>,
    pub refuses_count: Mutex<Option<EngineError>>,
    /// Why the next changes cannot be put into words.
    pub refuses_plan: Mutex<Option<EngineError>>,
    pub saved: Mutex<Vec<Vec<RowEdit>>>,
    /// There is more, but nothing to ask for it with.
    pub has_no_key: Mutex<bool>,
    pub order_at_first: Mutex<Option<Sort>>,
}

type Named = Vec<(String, Value)>;

fn inside<'a>(value: &'a mut Value, name: &String) -> Option<&'a mut Value> {
    let Value::Document(fields) = value else {
        return None;
    };
    let field = fields.iter_mut().find(|(it, _)| it == name)?;
    Some(&mut field.1)
}

impl FakeRows {
    fn named(&self, row: &[Value]) -> Named {
        match (&*self.columns.lock().unwrap(), row) {
            (Some(columns), _) => {
                let names = columns.iter().map(|column| column.name.clone());
                names.zip(row.iter().cloned()).collect()
            }
            (None, [Value::Document(fields)]) => fields.clone(),
            (None, _) => panic!("a row of documents has one"),
        }
    }

    fn row(&self, named: Named) -> Vec<Value> {
        match &*self.columns.lock().unwrap() {
            Some(columns) => {
                let value = |column: &Column| {
                    let field = named.iter().find(|(name, _)| *name == column.name);
                    field.map_or(Value::Null, |(_, value)| value.clone())
                };
                columns.iter().map(value).collect()
            }
            None => vec![Value::Document(named)],
        }
    }

    fn meets(&self, row: &[Value], filter: &str) -> bool {
        let named = self.named(row);
        filter.split(" and ").all(|condition| {
            let (name, value) = condition.split_once(' ').unwrap();
            let (is, value) = value.split_once(' ').unwrap();
            let field = named.iter().find(|(it, _)| it == name);
            let has_it = field.is_some_and(|(_, it)| format!("{it:?}") == value);
            has_it == (is == "is")
        })
    }

    fn found(&self, filter: Option<&str>) -> Vec<Vec<Value>> {
        let rows = self.rows.lock().unwrap().clone();
        let meets = |row: &Vec<Value>| filter.is_none_or(|filter| self.meets(row, filter));
        rows.into_iter().filter(meets).collect()
    }

    /// Answers with the rows there were when it was asked.
    pub async fn browse(&self, request: &BrowseRequest) -> Result<Page, EngineError> {
        let question = {
            let mut asked = self.asked.lock().unwrap();
            asked.push(request.clone());
            asked.len() - 1
        };
        let mut found = self.found(request.filter.as_deref());
        let refused = self.refuses.lock().unwrap().take();
        let is_released = || self.released.lock().unwrap().contains(&question);
        let mut holds = self.holds.subscribe();
        let go_on = holds.wait_for(|holds| !holds || is_released());
        go_on.await.unwrap();
        if let Some(error) = refused {
            return Err(error);
        }
        if request.sort.as_ref().is_some_and(|sort| sort.descending) {
            found.reverse();
        }
        let key = |row: &Vec<Value>| self.named(row).remove(0).1;
        let start = request.after.as_ref().map_or(0, |PageKey(after)| {
            1 + found
                .iter()
                .position(|row| [key(row)] == after[..])
                .unwrap()
        });
        let limit = usize::try_from(request.limit.get()).unwrap();
        let rows: Vec<_> = found.iter().skip(start).take(limit).cloned().collect();
        let has_more = found.len() > start + limit;
        let next = has_more.then(|| match *self.has_no_key.lock().unwrap() {
            true => PageKey(vec![]),
            false => PageKey(rows.last().map(key).into_iter().collect()),
        });
        let content = match self.columns.lock().unwrap().clone() {
            Some(columns) => PageContent::Rows { columns, rows },
            None => PageContent::Documents(rows.into_iter().flatten().collect()),
        };
        Ok(Page {
            content,
            next,
            order_at_first: self.order_at_first.lock().unwrap().clone(),
        })
    }

    /// Answers one question while the others are held.
    pub fn release(&self, question: usize) {
        self.released.lock().unwrap().push(question);
        self.holds.send_modify(|_| ());
    }

    pub async fn count(&self, filter: Option<String>) -> Result<u64, EngineError> {
        if let Some(error) = self.refuses_count.lock().unwrap().take() {
            return Err(error);
        }
        let count = self.found(filter.as_deref()).len();
        self.counted.lock().unwrap().push(filter);
        released(&self.holds_counts).await;
        Ok(count.try_into().unwrap())
    }

    /// Such as `status is Text("paid")`.
    pub fn filter(request: &FilterRequest) -> String {
        let conditions = request.conditions.iter().map(|condition| {
            let name = condition.path.join(".");
            match &condition.test {
                Test::Is(value) => format!("{name} is {value:?}"),
                Test::IsNot(value) => format!("{name} not {value:?}"),
                Test::HasType(types) => format!("{name} is {types:?}"),
            }
        });
        let within = request.within.iter().cloned();
        within.chain(conditions).collect::<Vec<_>>().join(" and ")
    }

    pub fn plan(edit: &RowEdit) -> String {
        match &edit.change {
            RowChange::Insert { fields } => format!("insert {fields:?}"),
            RowChange::Update { key, fields } => format!("update {key:?} {fields:?}"),
            RowChange::Replace { key, after, .. } => format!("replace {key:?} {after:?}"),
            RowChange::Delete { key, .. } => format!("delete {key:?}"),
        }
    }

    pub async fn save(&self, request: EditRequest) -> Result<(), EngineError> {
        let operation = Operation {
            summary: "change rows".to_owned(),
            source: String::new(),
            risk: Risk::Change,
            objects: vec![],
            traits: [].into(),
        };
        request.gate.admit(&operation).await?;
        self.saved.lock().unwrap().push(request.edits.clone());
        released(&self.holds_saves).await;
        if let Some(error) = self.refuses_save.lock().unwrap().take() {
            return Err(error);
        }
        let mut rows = self.rows.lock().unwrap().clone();
        for (edit, RowEdit { change, .. }) in request.edits.into_iter().enumerate() {
            let conflict = EngineError::EditConflict { edit };
            self.apply(change, &mut rows).ok_or(conflict)?;
        }
        *self.rows.lock().unwrap() = rows;
        Ok(())
    }

    /// `None` when somebody else changed the row.
    fn apply(&self, change: RowChange, rows: &mut Vec<Vec<Value>>) -> Option<()> {
        let place = |key: &Named, rows: &[Vec<Value>]| {
            rows.iter()
                .position(|row| key.iter().all(|field| self.named(row).contains(field)))
        };
        match change {
            RowChange::Insert { fields } => rows.push(self.row(fields)),
            RowChange::Update { key, fields } => {
                let place = place(&key, rows)?;
                let mut row = Value::Document(self.named(&rows[place]));
                for field in fields {
                    let now = field.path.iter().try_fold(&mut row, inside)?;
                    (*now == field.before).then_some(())?;
                    *now = field.after;
                }
                let Value::Document(row) = row else {
                    return None;
                };
                rows[place] = self.row(row);
            }
            RowChange::Replace { key, before, after } => {
                let place = place(&key, rows)?;
                (self.named(&rows[place]) == before).then_some(())?;
                rows[place] = self.row(after);
            }
            RowChange::Delete { key, before } => {
                let place = place(&key, rows)?;
                (self.named(&rows[place]) == before).then_some(())?;
                rows.remove(place);
            }
        }
        Some(())
    }
}

async fn released(holds: &watch::Sender<bool>) {
    let mut holds = holds.subscribe();
    holds.wait_for(|holds| !holds).await.unwrap();
}
