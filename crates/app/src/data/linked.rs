//! The rows in other tables that a row points to, and those that point to it.

use datawicket_core::{
    browse::{Condition, Test},
    catalog::{ObjectDetail, ObjectRef},
    engine::Column,
    value::Value,
};
use gpui::{Context, Task};

use super::{DataView, ask::AskError};
use crate::grid::is_no_value;

/// More would ask the server too much for a panel.
const MOST: usize = 20;

/// One place where linked rows are.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub object: ObjectRef,
    /// Tells apart two that lead to the same table.
    pub through: String,
    pub conditions: Vec<Condition>,
}

#[derive(Default)]
pub struct LinkedRows {
    pub links: Vec<Counted>,
    _counting: Vec<Task<()>>,
}

pub struct Counted {
    pub link: Link,
    pub count: Count,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Asking,
    Known(u64),
    Failed,
}

impl LinkedRows {
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    fn know(&mut self, position: usize, count: Option<u64>) {
        if let Some(counted) = self.links.get_mut(position) {
            counted.count = count.map_or(Count::Failed, Count::Known);
        }
    }

    pub fn is_only_one_to(&self, object: &ObjectRef) -> bool {
        let links = self.links.iter().map(|counted| &counted.link.object);
        links
            .filter(|it| it.path.last() == object.path.last())
            .count()
            == 1
    }

    fn is_about(&self, links: &[Link]) -> bool {
        let shown = self.links.iter().map(|counted| &counted.link);
        self.links.len() == links.len() && shown.eq(links)
    }
}

/// The columns that point to another table.
pub fn leading_away(detail: &ObjectDetail) -> Vec<String> {
    let away = detail.relations.iter();
    let away = away.filter(|relation| relation.from == detail.object);
    away.flat_map(|relation| relation.from_fields.clone())
        .collect()
}

/// What a relation calls a field, in a table or in a document.
fn value_of<'a>(
    field: &str,
    (row, columns): (&'a [Value], Option<&[Column]>),
) -> Option<&'a Value> {
    let value = match columns {
        Some(columns) => row.get(columns.iter().position(|it| it.name == field)?),
        None => field.split('.').try_fold(row.first()?, |value, name| {
            let Value::Document(fields) = value else {
                return None;
            };
            Some(&fields.iter().find(|(it, _)| it == name)?.1)
        }),
    };
    value.filter(|value| **value != Value::Null && !is_no_value(value))
}

fn conditions(
    pairs: (&[String], &[String]),
    row: (&[Value], Option<&[Column]>),
) -> Option<Vec<Condition>> {
    let (here, there) = pairs;
    let pairs = here.iter().zip(there);
    pairs
        .map(|(here, there)| {
            Some(Condition {
                path: match row.1 {
                    Some(_) => vec![there.clone()],
                    None => there.split('.').map(str::to_owned).collect(),
                },
                test: Test::Is(value_of(here, row)?.clone()),
            })
        })
        .collect()
}

/// Everything linked to this row. A null points to nothing.
pub fn links_of(detail: &ObjectDetail, row: (&[Value], Option<&[Column]>)) -> Vec<Link> {
    let object = &detail.object;
    let links = detail.relations.iter().flat_map(|relation| {
        let fields = relation.from_fields.join(", ");
        let away = (relation.from == *object).then(|| {
            let pairs = (&relation.from_fields[..], &relation.to_fields[..]);
            Some(Link {
                object: relation.to.clone(),
                through: fields.clone(),
                conditions: conditions(pairs, row)?,
            })
        });
        let here = (relation.to == *object).then(|| {
            let pairs = (&relation.to_fields[..], &relation.from_fields[..]);
            Some(Link {
                object: relation.from.clone(),
                through: format!("by {fields}"),
                conditions: conditions(pairs, row)?,
            })
        });
        [away.flatten(), here.flatten()].into_iter().flatten()
    });
    links.take(MOST).collect()
}

type Target = (ObjectRef, Vec<Condition>);

/// Where the value of this field leads.
pub fn link_at(
    detail: &ObjectDetail,
    (path, row, columns): (&[String], &[Value], Option<&[Column]>),
) -> Option<Target> {
    let field = path.join(".");
    let relation = detail
        .relations
        .iter()
        .find(|it| it.from == detail.object && it.from_fields.contains(&field))?;
    let pairs = (&relation.from_fields[..], &relation.to_fields[..]);
    Some((relation.to.clone(), conditions(pairs, (row, columns))?))
}

impl DataView {
    /// Counts what is linked to the selected row, once for each row. Only called while there is a
    /// panel to show it in.
    pub(super) fn follow_selected_row(&mut self, cx: &mut Context<Self>) {
        let links = self.links_of_selected(cx).unwrap_or_default();
        if self.linked.is_about(&links) {
            return;
        }
        let counting = links.iter().enumerate();
        let counting = counting.map(|link| self.count_linked(link, cx)).collect();
        let asking = links.into_iter().map(|link| Counted {
            link,
            count: Count::Asking,
        });
        self.linked = LinkedRows {
            links: asking.collect(),
            _counting: counting,
        };
    }

    fn count_linked(&self, (position, link): (usize, &Link), cx: &Context<Self>) -> Task<()> {
        let place = self.place().of_other(&link.object);
        let count = place.count_where(link.conditions.clone());
        let count = self.services.bridge.run(count);
        cx.spawn(async move |view, cx| {
            let count = count.await.unwrap_or(Err(AskError::NoAnswer));
            // The tab may be closed by now.
            view.update(cx, |view, cx| {
                view.linked.know(position, count.ok());
                cx.notify();
            })
            .unwrap_or(());
        })
    }

    fn links_of_selected(&self, cx: &Context<Self>) -> Option<Vec<Link>> {
        let sheet = &self.shown.as_ref()?.sheet;
        let row = sheet.values(sheet.selected(cx)?.row, cx)?;
        Some(links_of(self.detail()?, (row, sheet.columns(cx))))
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::catalog::{ObjectKind, Relation, RelationSource};

    use super::*;
    use crate::grid::Row;

    fn object(name: &str) -> ObjectRef {
        ObjectRef {
            kind: ObjectKind::Table,
            path: vec![name.to_owned()],
        }
    }

    fn relation((from, from_field): (&str, &str), (to, to_field): (&str, &str)) -> Relation {
        Relation {
            name: String::new(),
            source: RelationSource::Declared,
            from: object(from),
            from_fields: vec![from_field.to_owned()],
            to: object(to),
            to_fields: vec![to_field.to_owned()],
        }
    }

    fn orders() -> ObjectDetail {
        ObjectDetail {
            object: object("orders"),
            estimated_rows: None,
            size_bytes: None,
            comment: None,
            fields: vec![],
            indexes: None,
            relations: vec![
                relation(("orders", "customer_id"), ("customers", "id")),
                relation(("refunds", "order_id"), ("orders", "id")),
                relation(("orders", "replaces"), ("orders", "id")),
            ],
            constraints: vec![],
            sampled_documents: None,
        }
    }

    fn columns() -> Vec<Column> {
        let column = |name: &str| Column {
            name: name.to_owned(),
            type_name: String::new(),
        };
        ["id", "customer_id", "replaces"].map(column).to_vec()
    }

    fn found(links: Vec<Link>) -> Vec<(String, String, Test)> {
        let links = links.into_iter().map(|mut link| {
            let condition = link.conditions.remove(0);
            (
                link.object.path[0].clone(),
                condition.path.join("."),
                condition.test,
            )
        });
        links.collect()
    }

    #[test]
    fn two_links_to_one_table_are_told_apart() {
        let row: Row = [7, 3, 6].map(Value::Int32).into();
        let links = links_of(&orders(), (&row, Some(&columns())));
        let links = links.into_iter().map(|link| Counted {
            link,
            count: Count::Asking,
        });
        let linked = LinkedRows {
            links: links.collect(),
            _counting: vec![],
        };
        assert!(linked.is_only_one_to(&object("customers")));
        assert!(!linked.is_only_one_to(&object("orders")));
        let own = linked.links.iter().map(|counted| &counted.link);
        let own = own.filter(|link| link.object == object("orders"));
        let through: Vec<_> = own.map(|link| &link.through).collect();
        assert_eq!(through, ["replaces", "by replaces"]);
    }

    #[test]
    fn a_row_is_linked_both_ways_except_through_a_null() {
        let row: Row = [Value::Int32(7), Value::Int32(3), Value::Null].into();
        let is = |value| Test::Is(Value::Int32(value));
        let expected =
            |table: &str, field: &str, value| (table.to_owned(), field.to_owned(), is(value));
        assert_eq!(
            found(links_of(&orders(), (&row, Some(&columns())))),
            [
                expected("customers", "id", 3),
                expected("refunds", "order_id", 7),
                // The one that replaces this one.
                expected("orders", "replaces", 7),
            ]
        );
    }

    #[test]
    fn only_a_field_that_points_away_can_be_followed() {
        let row: Row = [Value::Int32(7), Value::Int32(3), Value::Null].into();
        let columns = columns();
        let leads = |field: &str| {
            let path = [field.to_owned()];
            let target = link_at(&orders(), (&path, &row, Some(&columns)));
            target.map(|(object, _)| object.path[0].clone())
        };
        assert_eq!(leads("customer_id"), Some("customers".to_owned()));
        assert_eq!(leads("id"), None);
        assert_eq!(leads("replaces"), None);
    }
}
