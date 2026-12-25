//! Finds and changes a value inside a row. A path is the position of a column, and then the way
//! down from there. A document is a row with one column.

use datawicket_core::value::Value;

use super::changes::is_same;
use crate::grid::Row;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub row: usize,
    pub path: Vec<usize>,
}

pub fn value_in<'a>(row: &'a [Value], path: &[usize]) -> Option<&'a Value> {
    let (column, below) = path.split_first()?;
    value_below(row.get(*column)?, below)
}

pub fn value_below<'a>(value: &'a Value, path: &[usize]) -> Option<&'a Value> {
    path.iter()
        .try_fold(value, |value, position| Some(child(value, *position)?.1))
}

/// What is left of this many bytes after a value. `None` when it is larger, which takes no longer
/// to find out for a very large one.
pub fn room_after(value: &Value, room: usize) -> Option<usize> {
    let inside = room.checked_sub(size_of::<Value>());
    if let Value::Array(items) = value {
        return items
            .iter()
            .try_fold(inside?, |room, it| room_after(it, room));
    }
    if let Value::Document(fields) = value {
        return fields.iter().try_fold(inside?, |room, (name, it)| {
            room_after(it, room.checked_sub(name.len())?)
        });
    }
    room.checked_sub(value.size())
}

/// With its name, when it has one.
fn child(value: &Value, position: usize) -> Option<(Option<&str>, &Value)> {
    if let Value::Array(items) = value {
        return Some((None, items.get(position)?));
    }
    let Value::Document(fields) = value else {
        return None;
    };
    let (name, field) = fields.get(position)?;
    Some((Some(name), field))
}

/// What the fields on the way down are called. A place in a list is its number.
pub fn names(value: &Value, path: &[usize]) -> Vec<String> {
    let mut names = Vec::with_capacity(path.len());
    let mut value = value;
    for position in path {
        let Some((name, inside)) = child(value, *position) else {
            break;
        };
        names.push(name.map_or_else(|| position.to_string(), str::to_owned));
        value = inside;
    }
    names
}

pub fn with_value(row: &Row, path: &[usize], new: Value) -> Row {
    let mut values = row.to_vec();
    if let Some((column, below)) = path.split_first()
        && let Some(value) = values.get_mut(*column)
        && let Some(place) = place_in(value, below)
    {
        *place = new;
    }
    values.into()
}

fn place_in<'a>(value: &'a mut Value, path: &[usize]) -> Option<&'a mut Value> {
    let Some((position, below)) = path.split_first() else {
        return Some(value);
    };
    if let Value::Array(items) = value {
        return place_in(items.get_mut(*position)?, below);
    }
    let Value::Document(fields) = value else {
        return None;
    };
    place_in(&mut fields.get_mut(*position)?.1, below)
}

/// The deepest places that hold all there is to change. A document that got or lost a field, and
/// a list that became longer or shorter, is one such place.
pub fn differences(before: &Value, after: &Value) -> Vec<Vec<usize>> {
    if is_same(before, after) {
        return Vec::new();
    }
    let below = |pairs: Vec<(&Value, &Value)>| {
        let pairs = pairs.into_iter().enumerate();
        pairs
            .flat_map(|(position, (before, after))| {
                differences(before, after)
                    .into_iter()
                    .map(move |rest| [vec![position], rest].concat())
            })
            .collect()
    };
    match (before, after) {
        (Value::Document(before), Value::Document(after)) if have_same_names(before, after) => {
            let pairs = before.iter().zip(after);
            below(pairs.map(|(one, other)| (&one.1, &other.1)).collect())
        }
        (Value::Array(before), Value::Array(after)) if before.len() == after.len() => {
            below(before.iter().zip(after).collect())
        }
        _ => vec![Vec::new()],
    }
}

fn have_same_names(one: &[(String, Value)], other: &[(String, Value)]) -> bool {
    one.len() == other.len() && one.iter().zip(other).all(|(a, b)| a.0 == b.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(fields: &[(&str, Value)]) -> Value {
        let fields = fields.iter().cloned();
        Value::Document(fields.map(|(name, it)| (name.to_owned(), it)).collect())
    }

    fn cart(total: i32, skus: &[&str]) -> Value {
        let skus = skus.iter().map(|it| Value::Text((*it).to_owned()));
        document(&[
            ("_id", Value::Int32(1)),
            ("price", document(&[("total", Value::Int32(total))])),
            ("skus", Value::Array(skus.collect())),
        ])
    }

    #[test]
    fn a_value_is_found_named_and_replaced_by_its_path() {
        let row: Row = [cart(5, &["mug"])].into();
        assert_eq!(value_in(&row, &[0, 1, 0]), Some(&Value::Int32(5)));
        assert_eq!(value_in(&row, &[0, 1, 0, 0]), None);
        assert_eq!(names(&row[0], &[1, 0]), ["price", "total"]);
        assert_eq!(names(&row[0], &[2, 0]), ["skus", "0"]);
        let changed = with_value(&row, &[0, 1, 0], Value::Int32(6));
        assert_eq!(changed[0], cart(6, &["mug"]));
        assert_eq!(with_value(&row, &[0], Value::Null)[0], Value::Null);
    }

    #[test]
    fn differences_are_as_deep_as_they_can_be() {
        let before = cart(5, &["mug", "hat"]);
        for (after, expected) in [
            (cart(5, &["mug", "hat"]), vec![]),
            (cart(6, &["mug", "hat"]), vec![vec![1, 0]]),
            (cart(6, &["mug", "cap"]), vec![vec![1, 0], vec![2, 1]]),
            (cart(5, &["mug"]), vec![vec![2]]),
            (document(&[("_id", Value::Int32(1))]), vec![vec![]]),
        ] {
            assert_eq!(differences(&before, &after), expected);
        }
    }
}
