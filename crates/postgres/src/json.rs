use serde_json::Value;

/// Where a text stops being JSON. Both count from one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this stops being JSON at line {line}, character {character}")]
pub struct NotJson {
    pub line: usize,
    pub character: usize,
}

pub fn check_json(text: &str) -> Result<(), NotJson> {
    match serde_json::from_str::<Value>(text) {
        Ok(_) => Ok(()),
        Err(error) => Err(NotJson {
            line: error.line(),
            character: error.column(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_where_a_text_stops_being_json() {
        for text in ["null", "1.10", r#"{"a": 1, "a": [2, "x"]}"#] {
            assert_eq!(check_json(text), Ok(()));
        }
        for (text, line, character) in [("{a: 1}", 1, 2), ("[1,\n]", 2, 1), ("1 2", 1, 3)] {
            assert_eq!(check_json(text), Err(NotJson { line, character }));
        }
    }
}
