use std::num::NonZeroU32;

use datawicket_core::browse::BrowseRequest;
use postgres_protocol::escape::escape_identifier;

use super::{
    filter::Filter,
    order::{Direction, Order, Start, Term},
};
use crate::catalog::{error::CatalogError, object::names};

pub(super) struct PageRequest<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    pub columns: Vec<&'a str>,
    pub order: &'a Order,
    pub filter: Option<&'a Filter>,
    pub start: Option<&'a Start>,
    pub limit: NonZeroU32,
}

pub(super) struct PageStatement {
    pub sql: String,
    /// How many of the selected columns are the table's. The terms of the order follow.
    pub columns: usize,
    pub parameters: Vec<Parameter>,
}

pub(super) struct Parameter {
    pub type_oid: u32,
    pub text: String,
}

/// A term with the parameter that holds where the page starts.
struct Bound<'a> {
    term: &'a Term,
    parameter: usize,
}

impl PageRequest<'_> {
    /// Selects the columns, then the terms of the order, and one row more than the limit.
    pub(super) fn statement(&self) -> PageStatement {
        let terms = &self.order.terms;
        let names = self.columns.iter().copied();
        let list: Vec<_> = names
            .chain(terms.iter().map(|term| term.name.as_str()))
            .map(escape_identifier)
            .collect();
        let table = qualified(self.schema, self.table);
        let select = format!("select {} from {table}", list.join(", "));
        let filter = self.filter.map(|filter| filter.sql.clone());
        let ending = format!(
            "{} limit {}",
            self.order_by(),
            u64::from(self.limit.get()) + 1
        );
        let selects: Vec<_> = self
            .places()
            .into_iter()
            .map(|place| where_clause(&[filter.clone(), place]))
            .map(|condition| format!("{select}{condition}{ending}"))
            .collect();
        PageStatement {
            sql: match selects.as_slice() {
                [only] => only.clone(),
                parts => format!("({}){ending}", parts.join(") union all (")),
            },
            columns: self.columns.len(),
            parameters: self.parameters(),
        }
    }

    /// By position, because a name would not work after `union all`.
    fn order_by(&self) -> String {
        let direction = match self.order.direction {
            Direction::Ascending => "asc",
            Direction::Descending => "desc",
        };
        let first = self.columns.len() + 1;
        let places: Vec<_> = (first..first + self.order.terms.len())
            .map(|place| format!("{place} {direction}"))
            .collect();
        match places.as_slice() {
            [] => String::new(),
            _ => format!(" order by {}", places.join(", ")),
        }
    }

    fn parameters(&self) -> Vec<Parameter> {
        let texts = self.start.iter().flat_map(|start| &start.0);
        self.order
            .terms
            .iter()
            .zip(texts)
            .filter_map(|(term, text)| {
                Some(Parameter {
                    type_oid: term.type_oid,
                    text: text.clone()?,
                })
            })
            .collect()
    }

    /// The parts of the table that come after the start of the page. Null sorts as the
    /// largest value. Two parts are two queries, because the server does not read an index
    /// in order for an `or`.
    fn places(&self) -> Vec<Option<String>> {
        let Some(start) = self.start else {
            return vec![None];
        };
        let Some((first, rest)) = self.order.terms.split_first() else {
            return vec![None];
        };
        let direction = self.order.direction;
        let name = escape_identifier(&first.name);
        let starts_at_null = start.0.first().is_some_and(Option::is_none);
        let after = match starts_at_null {
            true => format!("{name} is null and {}", after(rest, direction)),
            false => after(&self.order.terms, direction),
        };
        let other = match (starts_at_null, direction) {
            (false, Direction::Ascending) => Some(format!("{name} is null")),
            (true, Direction::Descending) => Some(format!("{name} is not null")),
            (true, Direction::Ascending) | (false, Direction::Descending) => None,
        };
        let other = other.filter(|_| first.nullable);
        [Some(after)].into_iter().chain(other.map(Some)).collect()
    }
}

/// `(a, b) < ($1, $2)` can use an index on both, but only if the operators for both are in
/// one schema.
fn after(terms: &[Term], direction: Direction) -> String {
    let bound: Vec<_> = terms
        .iter()
        .zip(1..)
        .map(|(term, parameter)| Bound { term, parameter })
        .collect();
    let groups: Vec<_> = bound
        .chunk_by(|left, right| left.term.operators == right.term.operators)
        .collect();
    after_groups(&groups, direction)
}

fn after_groups(groups: &[&[Bound<'_>]], direction: Direction) -> String {
    let (strict, loose) = match direction {
        Direction::Ascending => (">", ">="),
        Direction::Descending => ("<", "<="),
    };
    match groups {
        [] => "false".to_owned(),
        [last] => compare(last, strict),
        [first, rest @ ..] => format!(
            "{} and ({} or {})",
            compare(first, loose),
            compare(first, strict),
            after_groups(rest, direction)
        ),
    }
}

fn compare(group: &[Bound<'_>], operator: &str) -> String {
    let names: Vec<_> = group
        .iter()
        .map(|bound| escape_identifier(&bound.term.name))
        .collect();
    let parameters: Vec<_> = group
        .iter()
        .map(|bound| format!("${}", bound.parameter))
        .collect();
    format!(
        "({}) operator({}.{operator}) ({})",
        names.join(", "),
        escape_identifier(&group[0].term.operators),
        parameters.join(", ")
    )
}

fn qualified(schema: &str, table: &str) -> String {
    format!("{}.{}", escape_identifier(schema), escape_identifier(table))
}

fn where_clause(conditions: &[Option<String>]) -> String {
    let conditions: Vec<_> = conditions
        .iter()
        .flatten()
        .map(|condition| format!("({condition})"))
        .collect();
    match conditions.as_slice() {
        [] => String::new(),
        _ => format!(" where {}", conditions.join(" and ")),
    }
}

pub(super) fn count((schema, table): (&str, &str), filter: Option<&Filter>) -> String {
    let filter = where_clause(&[filter.map(|filter| filter.sql.clone())]);
    format!(
        "select pg_catalog.count(*) from {}{filter}",
        qualified(schema, table)
    )
}

/// The first page. It does not name the key that orders rows without a sort, which only
/// the server knows.
pub(crate) fn browse_source(request: &BrowseRequest) -> Result<String, CatalogError> {
    let [_, schema, table] = names(&request.object)?;
    let filter = request.filter.as_deref().map(Filter::parse).transpose()?;
    let order = request
        .sort
        .as_ref()
        .map(|sort| match sort.path.as_slice() {
            [name] => Ok(format!(
                "\norder by {}{}",
                escape_identifier(name),
                if sort.descending { " desc" } else { "" }
            )),
            _ => Err(CatalogError::NotSortable),
        });
    Ok(format!(
        "select *\nfrom {}{}{}\nlimit {}",
        qualified(schema, table),
        filter.map_or_else(String::new, |filter| format!("\nwhere {}", filter.sql)),
        order.transpose()?.unwrap_or_default(),
        request.limit
    ))
}
