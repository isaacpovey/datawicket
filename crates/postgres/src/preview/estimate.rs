use datawicket_core::{engine::Matched, value::Value};
use pg_query::{
    NodeEnum,
    protobuf::{DefElem, DefElemAction, ExplainStmt},
};
use serde_json::Value as Json;

use super::{Previewer, read::read};
use crate::{
    classify::Answer,
    error::PostgresError,
    tree::{self, name, node},
};

impl Previewer<'_> {
    /// How many rows the planner expects a statement to change, or to return if it changes none.
    /// It looks at the time and the settings too, so it knows nothing when those can be others.
    pub(super) async fn estimate(&self, statement: NodeEnum) -> Result<Matched, PostgresError> {
        let query = explain(statement).await?;
        let plan = match self.admit(&query).await? {
            Some(admitted) if admitted.answer == Answer::TheSame => {
                read(self.client, &query).await?
            }
            _ => return Ok(Matched::Unknown),
        };
        let rows = match plan.rows.as_slice() {
            [row] => match row.as_slice() {
                [Value::Json(plan)] => serde_json::from_str::<Json>(plan).ok(),
                _ => None,
            },
            _ => None,
        };
        let rows = rows.and_then(|plan| expected_rows(plan.pointer("/0/Plan")?));
        Ok(rows.map_or(Matched::Unknown, Matched::Estimate))
    }
}

async fn explain(statement: NodeEnum) -> Result<String, PostgresError> {
    tree::to_sql(NodeEnum::ExplainStmt(Box::new(ExplainStmt {
        query: Some(Box::new(node(statement))),
        options: vec![node(NodeEnum::DefElem(Box::new(DefElem {
            defname: "format".to_owned(),
            arg: Some(Box::new(name("json"))),
            defaction: DefElemAction::DefelemUnspec.into(),
            ..DefElem::default()
        })))],
    })))
    .await
}

fn expected_rows(plan: &Json) -> Option<u64> {
    let changes = changed_rows(plan);
    match changes.as_slice() {
        [] => rows_of(plan),
        _ => changes
            .into_iter()
            .try_fold(0, |total: u64, rows| total.checked_add(rows?)),
    }
}

/// One item for each change in the plan. A step that changes rows does not say how many,
/// but the step that finds them does.
fn changed_rows(plan: &Json) -> Vec<Option<u64>> {
    let steps = plan["Plans"].as_array().map_or(&[][..], Vec::as_slice);
    let finds_rows = |step: &&Json| step["Parent Relationship"] == "Outer";
    let here = (plan["Node Type"] == "ModifyTable")
        .then(|| steps.iter().find(finds_rows).and_then(rows_of));
    here.into_iter()
        .chain(steps.iter().flat_map(changed_rows))
        .collect()
}

fn rows_of(plan: &Json) -> Option<u64> {
    plan["Plan Rows"].as_u64()
}
