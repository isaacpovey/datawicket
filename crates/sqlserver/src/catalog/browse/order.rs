use datawicket_core::{
    browse::{PageKey, Sort},
    value::Value,
};

use crate::{
    catalog::error::CatalogError,
    table::{Table, TableColumn},
};

/// Only the first term may be null. All of them go in one direction, so that an index on them
/// can be read either way.
pub(super) struct Order<'a> {
    pub terms: Vec<&'a TableColumn>,
    pub descending: bool,
    pub tells_rows_apart: bool,
}

impl<'a> Order<'a> {
    pub(super) fn of(table: &'a Table, sort: Option<&Sort>) -> Result<Self, CatalogError> {
        let sorted = sort.map(|sort| sorted(table, sort)).transpose()?;
        let key = table.key();
        let descending = match sort {
            Some(sort) => sort.descending,
            // Newest first
            None => key.is_some(),
        };
        let tells_rows_apart = key.is_some();
        let rest = key.unwrap_or_default().into_iter();
        let rest = rest.filter(|term| sorted.is_none_or(|sorted| sorted.name != term.name));
        Ok(Self {
            terms: sorted.into_iter().chain(rest).collect(),
            descending,
            tells_rows_apart,
        })
    }

    /// The values that the page before ended at.
    pub(super) fn start<'k>(&self, key: &'k PageKey) -> Result<&'k [Value], CatalogError> {
        if !self.tells_rows_apart {
            return Err(CatalogError::NothingToPageBy);
        }
        let fits = |(term, value): (&&TableColumn, &Value)| term.nullable || *value != Value::Null;
        let is_whole = key.0.len() == self.terms.len() && self.terms.iter().zip(&key.0).all(fits);
        match is_whole {
            true => Ok(&key.0),
            false => Err(CatalogError::WrongPageKey),
        }
    }
}

fn sorted<'a>(table: &'a Table, sort: &Sort) -> Result<&'a TableColumn, CatalogError> {
    let [name] = sort.path.as_slice() else {
        return Err(CatalogError::NotSortable);
    };
    let column = table.column(name).filter(|column| column.has_order());
    column.ok_or(CatalogError::NotSortable)
}

pub(super) fn order_at_first(table: &Table) -> Option<Sort> {
    Some(Sort {
        path: vec![table.key()?.first()?.name.clone()],
        descending: true,
    })
}
