use datawicket_core::value::Value;
use datawicket_mongo::{ValueError, field_name_text, to_extended_json, to_shell_text};

use super::outline::{Inside, NodePath, Notation, inside, value_at};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Value,
    /// Of the field inside its document, as a filter names it.
    Path,
    Document,
}

/// `None` when there is nothing there, such as the path of a whole document.
pub fn copied(
    (root, notation): (&Value, Notation),
    (part, path): (Part, &NodePath),
) -> Option<Result<String, ValueError>> {
    let value = match part {
        Part::Value => value_at(root, path)?,
        Part::Path => return Some(Ok(field_path(root, path)?)),
        Part::Document => value_at(root, &document_of(root, path)?)?,
    };
    Some(match notation {
        Notation::Tree => to_shell_text(value),
        Notation::Json => Ok(to_extended_json(value)),
    })
}

/// `None` for the list around the documents.
pub fn document_of(root: &Value, path: &NodePath) -> Option<NodePath> {
    match inside(root) {
        Inside::Items(_) => path.0.first().map(|first| NodePath(vec![*first])),
        Inside::Nothing | Inside::Fields(_) => Some(NodePath::default()),
    }
}

/// `None` as well where a filter would take the path for another field: it reads a dot in a name as
/// a step inside and a `$` as an operator, and cannot say which of two fields of one name it means.
pub fn field_path(root: &Value, path: &NodePath) -> Option<String> {
    let document = document_of(root, path)?;
    let mut around = value_at(root, &document)?;
    let mut names = vec![];
    for position in &path.0[document.0.len()..] {
        let (name, value) = match inside(around) {
            Inside::Nothing => return None,
            Inside::Items(items) => (position.to_string(), items.get(*position)?),
            Inside::Fields(fields) => {
                let (name, value) = fields.get(*position)?;
                let is_only = || fields.iter().filter(|it| it.0 == *name).count() == 1;
                if !is_understood_in_path(name) || !is_only() {
                    return None;
                }
                (name.clone(), value)
            }
        };
        names.push(name);
        around = value;
    }
    (!names.is_empty()).then(|| field_name_text(&names.join(".")))
}

/// Whether a path with this name in it is about the field that has it.
pub fn is_understood_in_path(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('$') && !name.contains('.')
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    fn cart() -> Value {
        let field = |name: &str, value| (name.to_owned(), value);
        let item = Value::Document(vec![field("sku", Value::Text("A-1".to_owned()))]);
        Value::Document(vec![
            field("_id", Value::ObjectId([1; 12])),
            field("total", Value::Double(20.0)),
            field("items", Value::Array(vec![item])),
            field(
                "updatedAt",
                Value::TimestampTz(datetime!(2026-11-28 09:14:03 UTC)),
            ),
        ])
    }

    const DOCUMENT: &str = concat!(
        r#"{ _id: ObjectId("010101010101010101010101"), total: Double(20.0), "#,
        r#"items: [{ sku: "A-1" }], updatedAt: ISODate("2026-11-28T09:14:03Z") }"#,
    );

    fn text(
        (root, notation): (&Value, Notation),
        (part, steps): (Part, &[usize]),
    ) -> Option<String> {
        let path = NodePath(steps.to_vec());
        copied((root, notation), (part, &path)).map(Result::unwrap)
    }

    #[test]
    fn a_tree_is_copied_as_it_is_typed_into_mongosh() {
        let list = Value::Array(vec![Value::Null, cart()]);
        for (part, steps, expected) in [
            (Part::Value, &[1, 1][..], Some("Double(20.0)")),
            (Part::Value, &[1, 2, 0], Some(r#"{ sku: "A-1" }"#)),
            (Part::Value, &[1], Some(DOCUMENT)),
            (Part::Path, &[1, 1], Some("total")),
            (Part::Path, &[1, 2, 0, 0], Some(r#""items.0.sku""#)),
            (Part::Path, &[1], None),
            (Part::Document, &[1, 2, 0, 0], Some(DOCUMENT)),
            (Part::Document, &[1], Some(DOCUMENT)),
            (Part::Value, &[7], None),
        ] {
            assert_eq!(
                text((&list, Notation::Tree), (part, steps)).as_deref(),
                expected
            );
        }
    }

    #[test]
    fn a_single_document_is_the_document_of_all_its_fields() {
        let cart = cart();
        for (part, steps, expected) in [
            (Part::Document, &[2, 0, 0][..], Some(DOCUMENT)),
            (Part::Document, &[], Some(DOCUMENT)),
            (Part::Path, &[2, 0, 0], Some(r#""items.0.sku""#)),
            (Part::Path, &[], None),
        ] {
            assert_eq!(
                text((&cart, Notation::Tree), (part, steps)).as_deref(),
                expected
            );
        }
    }

    #[test]
    fn a_path_never_means_another_field() {
        let field = |name: &str, value| (name.to_owned(), value);
        let root = Value::Document(vec![
            field("a.b", Value::Int32(1)),
            field("a", Value::Document(vec![field("b", Value::Int32(2))])),
            field("$price", Value::Null),
            field("", Value::Null),
            field("a", Value::Null),
            field("first name", Value::Null),
            field(
                "list",
                Value::Array(vec![Value::Document(vec![field("$id", Value::Null)])]),
            ),
            field("user", Value::Document(vec![field("b", Value::Int32(2))])),
        ]);
        for (steps, expected) in [
            (&[0][..], None),
            (&[1], None),
            (&[1, 0], None),
            (&[2], None),
            (&[3], None),
            (&[4], None),
            (&[5], Some(r#""first name""#)),
            (&[6, 0], Some(r#""list.0""#)),
            (&[7, 0], Some(r#""user.b""#)),
            (&[6, 0, 0], None),
        ] {
            let path = NodePath(steps.to_vec());
            assert_eq!(field_path(&root, &path).as_deref(), expected, "{steps:?}");
        }
    }

    #[test]
    fn json_is_copied_as_extended_json() {
        let list = Value::Array(vec![cart()]);
        assert_eq!(
            text((&list, Notation::Json), (Part::Value, &[0, 3])).as_deref(),
            Some(r#"{"$date":"2026-11-28T09:14:03Z"}"#)
        );
        assert_eq!(
            text((&list, Notation::Json), (Part::Path, &[0, 3])).as_deref(),
            Some("updatedAt")
        );
    }

    #[test]
    fn what_mongosh_would_change_is_refused() {
        let numbered = Value::Document(vec![
            ("a".to_owned(), Value::Null),
            ("1".to_owned(), Value::Null),
        ]);
        let refused = copied(
            (&numbered, Notation::Tree),
            (Part::Value, &NodePath::default()),
        );
        assert_eq!(refused, Some(Err(ValueError::NoShellOrder)));
    }
}
