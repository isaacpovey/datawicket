use datawicket_core::value::Value;

const MAX_LENGTH: usize = 80;
const CUT: char = '…';

/// The last character says when something was cut off.
pub(super) fn shortened(mut value: Value) -> Value {
    if let Value::Text(text) | Value::Tagged { text, .. } = &mut value
        && text.chars().count() > MAX_LENGTH
    {
        *text = text.chars().take(MAX_LENGTH - 1).chain([CUT]).collect();
    }
    if let Value::Bytes(bytes) = &mut value {
        bytes.truncate(MAX_LENGTH);
    }
    value
}

/// Not a number is not even equal to itself.
pub(super) fn is_same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Double(left), Value::Double(right)) => left.to_bits() == right.to_bits(),
        _ => left == right,
    }
}

/// About what an example takes.
pub(super) fn bytes(example: &Value) -> usize {
    let text =
        if let Value::Text(text) | Value::Tagged { text, .. } | Value::Decimal(text) = example {
            text.len()
        } else {
            MAX_LENGTH
        };
    size_of::<Value>() + text
}
