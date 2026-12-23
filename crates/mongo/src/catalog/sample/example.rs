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
        // Cutting it short would keep all of its memory
        *bytes = bytes.iter().copied().take(MAX_LENGTH).collect();
    }
    value
}

/// Not a number is not even equal to itself.
pub(super) fn is_same(left: &Value, right: &Value) -> bool {
    if let (Value::Double(left), Value::Double(right)) = (left, right) {
        return left.to_bits() == right.to_bits();
    }
    left == right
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_binary_is_not_kept() {
        let Value::Bytes(shown) = shortened(Value::Bytes(vec![7; 1024 * 1024])) else {
            panic!("not bytes");
        };
        assert_eq!(shown, [7; MAX_LENGTH]);
        assert!(shown.capacity() <= 2 * MAX_LENGTH);
    }
}
