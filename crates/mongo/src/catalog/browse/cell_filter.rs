//! Writes the filter that finds the documents with, or without, the value of a field.

use datawicket_core::browse::{Condition, FilterRequest, Test};
use mongodb::bson::{Bson, Document, doc};

use super::{filter::parse, order::dotted, page::shell_text};
use crate::{catalog::error::CatalogError, value::to_bson};

pub(crate) fn filter_source(request: &FilterRequest) -> Result<String, CatalogError> {
    let within = request.within.as_deref().map(parse).transpose()?;
    let new = request.conditions.iter().map(condition);
    let new = new.collect::<Result<Vec<_>, _>>()?;
    if new.is_empty() {
        return Err(CatalogError::NotFilterable);
    }
    let all: Vec<_> = within.into_iter().chain(new).collect();
    let source = shell_text(&together(all))?;
    // A script can hold values that a filter box cannot, such as code
    match shell_text(&parse(&source)?)? == source {
        true => Ok(source),
        false => Err(CatalogError::NotAFilterValue),
    }
}

/// One document can hold all the conditions unless two of them have the same name.
fn together(all: Vec<Document>) -> Document {
    let names: usize = all.iter().map(Document::len).sum();
    let merged: Document = all.iter().flat_map(Document::clone).collect();
    match merged.len() == names {
        true => merged,
        false => doc! { "$and": all },
    }
}

fn condition(condition: &Condition) -> Result<Document, CatalogError> {
    let path = dotted(&condition.path).ok_or(CatalogError::NotFilterable)?;
    Ok(doc! { path: match &condition.test {
        Test::Is(value) => is(to_bson(value)?),
        Test::IsNot(value) => is_not(to_bson(value)?),
        Test::HasType(types) => doc! { "$type": types }.into(),
    } })
}

/// Written plainly, a regular expression finds the text that it matches, and a document can be
/// taken for conditions.
fn is(value: Bson) -> Bson {
    match matches!(value, Bson::RegularExpression(_) | Bson::Document(_)) {
        true => doc! { "$eq": value }.into(),
        false => value,
    }
}

/// `$ne` does not take a regular expression.
fn is_not(value: Bson) -> Bson {
    match matches!(value, Bson::RegularExpression(_)) {
        true => doc! { "$not": { "$eq": value } }.into(),
        false => doc! { "$ne": value }.into(),
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::value::Value;

    use super::*;

    fn on(path: &[&str], test: Test) -> Condition {
        let path = path.iter().map(|name| (*name).to_owned()).collect();
        Condition { path, test }
    }

    fn within(typed: Option<&str>, conditions: Vec<Condition>) -> Result<String, CatalogError> {
        let within = typed.map(str::to_owned);
        filter_source(&FilterRequest { within, conditions })
    }

    #[test]
    fn a_value_becomes_a_condition() {
        let is = |name: &str, value| vec![on(&[name], Test::Is(value))];
        let seven = || is("total", Value::Int32(7));
        let not_seven = vec![on(&["total"], Test::IsNot(Value::Int32(7)))];
        let types = vec![on(
            &["a", "b"],
            Test::HasType(vec!["string".to_owned(), "symbol".to_owned()]),
        )];
        let empty = Value::Document(vec![]);
        for (typed, conditions, written) in [
            (None, seven(), "{ total: 7 }"),
            (None, not_seven, "{ total: { $ne: 7 } }"),
            (None, types, r#"{ "a.b": { $type: ["string", "symbol"] } }"#),
            (None, is("a", empty), "{ a: { $eq: {} } }"),
            (Some("{}"), seven(), "{ total: 7 }"),
            (Some("{ a: 1 /* x */ }"), seven(), "{ a: 1, total: 7 }"),
            (
                Some("{ total: { $gt: 5 } }"),
                seven(),
                "{ $and: [{ total: { $gt: 5 } }, { total: 7 }] }",
            ),
        ] {
            assert_eq!(within(typed, conditions).unwrap(), written);
        }
    }

    #[test]
    fn what_no_filter_can_say_is_refused() {
        let is = |path: &[&str], value| vec![on(path, Test::Is(value))];
        let tagged = |type_name: &str| Value::Tagged {
            type_name: type_name.to_owned(),
            text: String::new(),
        };
        for (typed, conditions) in [
            (None, vec![]),
            (Some("{ a: 1 }"), vec![]),
            (Some("{ a: f() }"), is(&["b"], Value::Null)),
            (None, is(&[], Value::Null)),
            (None, is(&["a.b"], Value::Null)),
            (None, is(&["a", ""], Value::Null)),
            (None, is(&["$a"], Value::Null)),
            (None, is(&["__proto__"], Value::Null)),
            (None, is(&["a"], tagged("undefined"))),
            (None, is(&["a"], tagged("javascript"))),
            (None, is(&["a"], tagged("unreadable"))),
            (None, is(&["a"], Value::Json("{}".to_owned()))),
            (None, is(&["a"], Value::Text("x".repeat(300 * 1024)))),
        ] {
            let asked = format!("{typed:?} {conditions:?}");
            assert!(within(typed, conditions).is_err(), "{asked:.200}");
        }
    }
}
