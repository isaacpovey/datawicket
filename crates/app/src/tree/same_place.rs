use datawicket_core::value::Value;

use super::outline::NodePath;

/// The way to a value inside its document, to find it in another version of that document.
pub struct Steps(Vec<Step>);

enum Step {
    Field {
        name: String,
        position: usize,
    },
    /// In a list that got longer or shorter it may be another one.
    Item {
        position: usize,
        of: usize,
    },
}

impl Step {
    fn to(value: &Value, position: usize) -> Option<(Self, &Value)> {
        if let Value::Array(items) = value {
            let of = items.len();
            return Some((Self::Item { position, of }, items.get(position)?));
        }
        let Value::Document(fields) = value else {
            return None;
        };
        let (name, value) = fields.get(position)?;
        let name = name.clone();
        Some((Self::Field { name, position }, value))
    }

    fn within<'a>(&self, value: &'a Value) -> Option<(usize, &'a Value)> {
        match (self, value) {
            (Self::Item { position, of }, Value::Array(items)) if items.len() == *of => {
                Some((*position, items.get(*position)?))
            }
            (Self::Field { name, position }, Value::Document(fields)) => {
                // A name can be there more than once.
                let stayed = fields.get(*position).is_some_and(|field| field.0 == *name);
                let position = match stayed {
                    true => *position,
                    false => fields.iter().position(|field| field.0 == *name)?,
                };
                Some((position, &fields.get(position)?.1))
            }
            _ => None,
        }
    }
}

impl Steps {
    /// `path` starts with the place of the document in the list.
    pub fn to(documents: &Value, NodePath(path): &NodePath) -> Option<Self> {
        let (_, mut value) = Step::to(documents, *path.first()?)?;
        let mut steps = Vec::with_capacity(path.len());
        for position in &path[1..] {
            let (step, inside) = Step::to(value, *position)?;
            steps.push(step);
            value = inside;
        }
        Some(Self(steps))
    }

    pub fn within(&self, (document, documents): (usize, &Value)) -> Option<NodePath> {
        let (_, mut value) = Step::to(documents, document)?;
        let mut path = vec![document];
        for step in &self.0 {
            let (position, inside) = step.within(value)?;
            path.push(position);
            value = inside;
        }
        Some(NodePath(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(fields: Vec<(&str, Value)>) -> Value {
        let fields = fields.into_iter();
        Value::Document(fields.map(|(name, it)| (name.to_owned(), it)).collect())
    }

    fn cart(name: &str, skus: usize) -> Value {
        document(vec![
            ("_id", Value::Int32(1)),
            (name, document(vec![("total", Value::Null)])),
            ("skus", Value::Array(vec![Value::Null; skus])),
        ])
    }

    #[test]
    fn a_field_is_found_by_its_name_and_an_item_only_in_a_list_as_long() {
        let before = Value::Array(vec![Value::Null, cart("price", 2)]);
        let moved = document(vec![
            ("skus", Value::Array(vec![Value::Null; 2])),
            ("price", document(vec![("total", Value::Null)])),
        ]);
        for (path, after, expected) in [
            (vec![1], cart("cost", 0), Some(vec![0])),
            (vec![1, 1, 0], cart("price", 2), Some(vec![0, 1, 0])),
            (vec![1, 2, 1], moved.clone(), Some(vec![0, 0, 1])),
            (vec![1, 1, 0], moved.clone(), Some(vec![0, 1, 0])),
            (vec![1, 0], moved, None),
            (vec![1, 1, 0], cart("cost", 2), None),
            (vec![1, 2, 1], cart("price", 3), None),
            (vec![1, 1, 0], Value::Null, None),
        ] {
            let steps = Steps::to(&before, &NodePath(path)).unwrap();
            let found = steps.within((0, &Value::Array(vec![after])));
            assert_eq!(found, expected.map(NodePath));
        }
    }
}
