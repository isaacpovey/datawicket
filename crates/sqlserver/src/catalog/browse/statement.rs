use std::num::NonZeroU32;

use datawicket_core::{browse::BrowseRequest, value::Value};

use super::{filter::Filter, order::Order};
use crate::{
    catalog::{error::CatalogError, object::names},
    connection::Query,
    encode::encode,
    sql::quoted,
    table::{Table, TableColumn},
};

pub(super) struct PageRequest<'a> {
    /// Schema and name.
    pub place: (&'a str, &'a str),
    pub table: &'a Table,
    pub order: &'a Order<'a>,
    pub filter: Option<&'a Filter>,
    pub start: Option<&'a [Value]>,
    pub limit: NonZeroU32,
}

impl PageRequest<'_> {
    /// Selects one row more than the limit.
    pub(super) fn query(&self) -> Result<Query, CatalogError> {
        let columns = self.table.columns.iter().map(TableColumn::quoted);
        let columns: Vec<_> = columns.collect();
        let direction = if self.order.descending { " desc" } else { "" };
        let order = self.order.terms.iter();
        let order: Vec<_> = order
            .map(|term| format!("{}{direction}", term.quoted()))
            .collect();
        let order = match order.as_slice() {
            [] => String::new(),
            terms => format!(" order by {}", terms.join(", ")),
        };
        let filter = self.filter.map(Filter::condition);
        let start = self.start.map(|start| format!("({})", self.after(start)));
        let mut parameters = vec![];
        for value in self.start.unwrap_or_default() {
            parameters.push(encode(value)?.parameter());
        }
        Ok(Query {
            sql: format!(
                "select top ({}) {} from {}{}{order}",
                u64::from(self.limit.get()) + 1,
                columns.join(", "),
                qualified(self.place),
                where_clause([filter, start]),
            ),
            parameters,
        })
    }

    /// The rows that come after the start of the page. Null sorts as the smallest value.
    fn after(&self, start: &[Value]) -> String {
        let Some((first, rest)) = self.order.terms.split_first() else {
            return "1 = 0".to_owned();
        };
        let name = first.quoted();
        let descending = self.order.descending;
        let sign = if descending { '<' } else { '>' };
        let rest = after((rest, 1), sign);
        if start.first() == Some(&Value::Null) {
            let within = format!("{name} is null and ({rest})");
            return match descending {
                true => within,
                false => format!("{within} or {name} is not null"),
            };
        }
        let after = after((&self.order.terms, 0), sign);
        match first.nullable && descending {
            true => format!("{after} or {name} is null"),
            false => after,
        }
    }
}

/// `a <= @p0 and (a < @p0 or b < @p1)`, which can use an index on both.
fn after((terms, place): (&[&TableColumn], usize), sign: char) -> String {
    let Some((first, rest)) = terms.split_first() else {
        return "1 = 0".to_owned();
    };
    let (name, value) = (first.quoted(), first.converted(&format!("@p{place}")));
    if rest.is_empty() {
        return format!("{name} {sign} {value}");
    }
    let rest = after((rest, place + 1), sign);
    format!("{name} {sign}= {value} and ({name} {sign} {value} or {rest})")
}

pub(super) fn qualified((schema, table): (&str, &str)) -> String {
    format!("{}.{}", quoted(schema), quoted(table))
}

fn where_clause(conditions: [Option<String>; 2]) -> String {
    let conditions: Vec<_> = conditions.into_iter().flatten().collect();
    match conditions.as_slice() {
        [] => String::new(),
        conditions => format!(" where {}", conditions.join(" and ")),
    }
}

pub(super) fn count(place: (&str, &str), filter: Option<&Filter>) -> String {
    let filter = where_clause([filter.map(Filter::condition), None]);
    format!("select count_big(*) from {}{filter}", qualified(place))
}

/// The first page. It does not name the key that orders rows without a sort, which only the
/// server knows.
pub(crate) fn browse_source(request: &BrowseRequest) -> Result<String, CatalogError> {
    let [_, schema, table] = names(&request.object)?;
    let filter = request.filter.as_deref().map(Filter::parse).transpose()?;
    let order = match request.sort.as_ref().map(|sort| (&*sort.path, sort)) {
        None => String::new(),
        Some(([name], sort)) => {
            let direction = if sort.descending { " desc" } else { "" };
            format!("\norder by {}{direction}", quoted(name))
        }
        Some(_) => return Err(CatalogError::NotSortable),
    };
    let filter = filter.map_or_else(String::new, |filter| format!("\nwhere {}", filter.text()));
    Ok(format!(
        "select top ({}) *\nfrom {}{filter}{order}",
        request.limit,
        qualified((schema, table)),
    ))
}
