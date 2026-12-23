use std::iter::{once, repeat_n};

/// OpenSSH's pattern lists: one `!pattern` that matches rules the whole list out.
pub fn list_matches<'a>(patterns: impl IntoIterator<Item = &'a str>, text: &str) -> bool {
    patterns
        .into_iter()
        .filter_map(|pattern| match pattern.strip_prefix('!') {
            Some(excluded) => matches(excluded, text).then_some(false),
            None => matches(pattern, text).then_some(true),
        })
        .reduce(|all, included| all && included)
        .unwrap_or(false)
}

/// Keeps the set of text positions the pattern so far can end at, so that
/// many `*` cost no more than one.
fn matches(pattern: &str, text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let start: Vec<bool> = once(true).chain(repeat_n(false, text.len())).collect();
    pattern
        .chars()
        .fold(start, |ends, symbol| advance(&ends, symbol, &text))
        .last()
        .is_some_and(|whole_text| *whole_text)
}

fn advance(ends: &[bool], symbol: char, text: &[char]) -> Vec<bool> {
    match symbol {
        '*' => ends
            .iter()
            .scan(false, |reached, end| {
                *reached |= end;
                Some(*reached)
            })
            .collect(),
        symbol => once(false)
            .chain(
                ends.iter()
                    .zip(text)
                    .map(|(end, next)| *end && (symbol == '?' || symbol == *next)),
            )
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_openssh() {
        let cases = [
            ("bastion", "bastion", true),
            ("bastion", "bastion2", false),
            ("*", "", true),
            ("*.shop.example", "db.shop.example", true),
            ("*.shop.example", "shop.example", false),
            ("db?", "db1", true),
            ("db?", "db", false),
            ("d*b*1", "database1", true),
            ("[db]:2222", "[db]:2222", true),
            ("*,!db1", "db1", false),
            ("!db1,*", "db1", false),
            ("*,!db1", "db2", true),
            ("!db1", "db2", false),
        ];
        for (patterns, text, expected) in cases {
            assert_eq!(
                list_matches(patterns.split(','), text),
                expected,
                "{patterns} against {text}"
            );
        }
    }

    #[test]
    fn many_stars_stay_cheap() {
        assert!(!list_matches(
            [format!("{}b", "a*".repeat(2_000)).as_str()],
            &"a".repeat(2_000)
        ));
    }
}
