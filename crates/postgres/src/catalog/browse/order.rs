use datawicket_core::{
    browse::{PageKey, Sort},
    value::Value,
};
use tokio_postgres::types::Type;

use crate::catalog::error::CatalogError;

pub(super) struct TableColumn {
    pub name: String,
    pub type_oid: u32,
    pub nullable: bool,
    /// The schema of the operators that agree with `order by`. `None` if it has no order.
    pub operators: Option<String>,
}

/// What `browse_relation.sql` and `browse_columns.sql` say about a table or view.
pub(super) struct Table {
    /// The ones this user may read.
    pub columns: Vec<TableColumn>,
    /// Empty without a unique key.
    pub key: Vec<String>,
    pub place: Place,
}

/// Whether where a row is stored tells it apart.
#[derive(Clone, Copy)]
pub(super) enum Place {
    Nowhere,
    InTable,
    /// Each partition or child table counts its rows on its own.
    InTableAndPart,
}

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Ascending,
    Descending,
}

#[derive(Clone)]
pub(super) struct Term {
    pub name: String,
    pub type_oid: u32,
    pub nullable: bool,
    pub operators: String,
}

/// Only the first term may be null. All of them go in one direction, so that an index
/// on them can be read either way.
pub(super) struct Order {
    pub terms: Vec<Term>,
    pub direction: Direction,
    pub tells_rows_apart: bool,
}

impl Table {
    pub(super) fn order(&self, sort: Option<&Sort>) -> Result<Order, CatalogError> {
        let sorted = sort.map(|sort| self.sorted(sort)).transpose()?;
        let key = self.key_terms();
        let direction = match sort {
            Some(sort) if sort.descending => Direction::Descending,
            // Newest first
            None if key.is_some() => Direction::Descending,
            Some(_) | None => Direction::Ascending,
        };
        let identity = key.unwrap_or_else(|| self.place.terms());
        let tells_rows_apart = !identity.is_empty();
        let rest = identity.into_iter().filter(|term| {
            sorted
                .as_ref()
                .is_none_or(|sorted| sorted.name != term.name)
        });
        Ok(Order {
            terms: sorted.iter().cloned().chain(rest).collect(),
            direction,
            tells_rows_apart,
        })
    }

    pub(super) fn order_at_first(&self) -> Option<Sort> {
        let first = self.key_terms()?.into_iter().next()?;
        Some(Sort {
            path: vec![first.name],
            descending: true,
        })
    }

    fn sorted(&self, sort: &Sort) -> Result<Term, CatalogError> {
        let [name] = sort.path.as_slice() else {
            return Err(CatalogError::NotSortable);
        };
        self.term(name).ok_or(CatalogError::NotSortable)
    }

    fn term(&self, name: &str) -> Option<Term> {
        let column = self.columns.iter().find(|column| column.name == name)?;
        Some(Term {
            name: column.name.clone(),
            type_oid: column.type_oid,
            nullable: column.nullable,
            operators: column.operators.clone()?,
        })
    }

    fn key_terms(&self) -> Option<Vec<Term>> {
        let terms: Vec<_> = self
            .key
            .iter()
            .map(|name| self.term(name))
            .collect::<Option<_>>()?;
        (!terms.is_empty()).then_some(terms)
    }
}

impl Place {
    fn terms(self) -> Vec<Term> {
        match self {
            Self::Nowhere => vec![],
            Self::InTable => vec![system_term("ctid", &Type::TID)],
            Self::InTableAndPart => vec![
                system_term("tableoid", &Type::OID),
                system_term("ctid", &Type::TID),
            ],
        }
    }
}

fn system_term(name: &str, ty: &Type) -> Term {
    Term {
        name: name.to_owned(),
        type_oid: ty.oid(),
        nullable: false,
        operators: "pg_catalog".to_owned(),
    }
}

/// The text of each term in the last row of the page before, as the server wrote it.
#[derive(Debug, PartialEq)]
pub(super) struct Start(pub Vec<Option<String>>);

impl Start {
    pub(super) fn parse(order: &Order, key: &PageKey) -> Result<Self, CatalogError> {
        if !order.tells_rows_apart {
            return Err(CatalogError::NothingToPageBy);
        }
        if key.0.len() != order.terms.len() {
            return Err(CatalogError::WrongPageKey);
        }
        let texts = key
            .0
            .iter()
            .zip(&order.terms)
            .map(|(value, term)| start_text(value, term));
        Ok(Self(texts.collect::<Result<_, _>>()?))
    }
}

fn start_text(value: &Value, term: &Term) -> Result<Option<String>, CatalogError> {
    if let Value::Text(text) = value {
        return Ok(Some(text.clone()));
    }
    if *value == Value::Null && term.nullable {
        return Ok(None);
    }
    Err(CatalogError::WrongPageKey)
}
