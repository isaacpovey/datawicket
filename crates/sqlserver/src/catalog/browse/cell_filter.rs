//! Writes the filter that finds the rows with, or without, the value of a cell.

use datawicket_core::{
    browse::{Condition, FilterRequest, Test},
    value::Value,
};

use super::filter::{Filter, MAX_FILTER_BYTES};
use crate::{catalog::error::CatalogError, encode::encode, sql::quoted};

pub(crate) fn filter_source(request: &FilterRequest) -> Result<String, CatalogError> {
    if request.conditions.is_empty() {
        return Err(CatalogError::NotFilterable);
    }
    let within = request.within.as_deref().map(Filter::parse).transpose()?;
    let within = within.map(|filter| match filter.needs_parentheses() {
        true => filter.condition(),
        false => filter.text().to_owned(),
    });
    let new = request.conditions.iter().map(condition);
    let all = within.into_iter().map(Ok).chain(new);
    let all = all.collect::<Result<Vec<_>, _>>()?.join(" and ");
    Ok(Filter::parse(&all)?.text().to_owned())
}

fn condition(condition: &Condition) -> Result<String, CatalogError> {
    let [column] = condition.path.as_slice() else {
        return Err(CatalogError::NotFilterable);
    };
    let column = quoted(column);
    match &condition.test {
        Test::Is(Value::Null) => Ok(format!("{column} is null")),
        Test::IsNot(Value::Null) => Ok(format!("{column} is not null")),
        Test::Is(value) => {
            let (left, right) = sides(&column, value)?;
            Ok(format!("{left} = {right}"))
        }
        Test::IsNot(value) => {
            let (left, right) = sides(&column, value)?;
            Ok(format!("({left} <> {right} or {column} is null)"))
        }
        Test::HasType(_) => Err(CatalogError::NotFilterable),
    }
}

fn sides(column: &str, value: &Value) -> Result<(String, String), CatalogError> {
    let written = encode(value)?.literal();
    if written.len() > MAX_FILTER_BYTES {
        return Err(CatalogError::FilterTooLong);
    }
    let is_xml = |name: &str| name == "xml";
    match value {
        Value::Tagged { type_name, .. } if !is_xml(type_name) => Err(CatalogError::NotFilterable),
        // These have no `=`.
        Value::Json(_) | Value::Tagged { .. } => {
            Ok((format!("cast({column} as nvarchar(max))"), written))
        }
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Decimal(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::ObjectId(_)
        | Value::Array(_)
        | Value::Document(_) => Ok((column.to_owned(), written)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(within: Option<&str>, test: Test) -> Result<String, CatalogError> {
        filter_source(&FilterRequest {
            within: within.map(str::to_owned),
            conditions: vec![Condition {
                path: vec!["status".to_owned()],
                test,
            }],
        })
    }

    #[test]
    fn conditions() {
        let text = || Value::Text("it's".to_owned());
        for (within, test, expected) in [
            (None, Test::Is(Value::Null), "[status] is null"),
            (None, Test::IsNot(Value::Null), "[status] is not null"),
            (None, Test::Is(Value::Int32(5)), "[status] = 5"),
            (None, Test::Is(text()), "[status] = 'it''s'"),
            (
                None,
                Test::IsNot(text()),
                "([status] <> 'it''s' or [status] is null)",
            ),
            (
                None,
                Test::Is(Value::Json("{}".to_owned())),
                "cast([status] as nvarchar(max)) = '{}'",
            ),
            (
                Some("id = 1"),
                Test::Is(Value::Null),
                "id = 1 and [status] is null",
            ),
            (
                Some("id = 1 or id = 2"),
                Test::Is(Value::Null),
                "(id = 1 or id = 2) and [status] is null",
            ),
        ] {
            assert_eq!(written(within, test).unwrap(), expected);
        }
    }

    #[test]
    fn what_cannot_be_a_condition() {
        let nothing = FilterRequest {
            within: Some("id = 1".to_owned()),
            conditions: vec![],
        };
        assert!(filter_source(&nothing).is_err());
        assert!(written(None, Test::HasType(vec![])).is_err());
        assert!(written(None, Test::Is(Value::Array(vec![]))).is_err());
        assert!(written(Some("id = 1) or (1 = 1"), Test::Is(Value::Null)).is_err());
    }
}
