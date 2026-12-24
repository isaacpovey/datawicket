use super::shape::Path;

/// Longer names are compared by their start.
const LONGEST_NAME: usize = 60;

/// The field that a name could be a slip of, or the end of.
pub fn nearest(name: &str, paths: &[Path<'_>]) -> Option<String> {
    let typed = letters(name);
    let most = (typed.len() / 3).max(1);
    let distance = |path: &Path<'_>| {
        let whole = letters(&path.names.join("."));
        let last = path.names.last().map(|last| letters(last));
        let is_end = path.names.len() > 1 && last.as_ref() == Some(&typed);
        match is_end {
            true => Some(1),
            false if whole.len().abs_diff(typed.len()) > most => None,
            false => Some(slips(&typed, &whole)).filter(|slips| *slips <= most),
        }
    };
    let near = paths
        .iter()
        .filter_map(|path| Some((distance(path)?, path)));
    let (_, path) = near.min_by_key(|(distance, _)| *distance)?;
    Some(path.names.join("."))
}

fn letters(name: &str) -> Vec<char> {
    let letters = name.chars().flat_map(char::to_lowercase);
    letters.take(LONGEST_NAME).collect()
}

/// How many letters are wrong, missing, too many, or swapped with the next.
fn slips(one: &[char], other: &[char]) -> usize {
    let mut before: Vec<usize> = vec![];
    let mut above: Vec<usize> = (0..=other.len()).collect();
    for (row, letter) in one.iter().enumerate() {
        let mut current = vec![row + 1];
        for (column, compared) in other.iter().enumerate() {
            let changed = above[column] + usize::from(letter != compared);
            let added = above[column + 1].min(current[column]) + 1;
            let is_swapped =
                row > 0 && column > 0 && one[row - 1] == *compared && other[column - 1] == *letter;
            let swapped = match is_swapped {
                true => before[column - 1] + 1,
                false => usize::MAX,
            };
            current.push(changed.min(added).min(swapped));
        }
        before = std::mem::replace(&mut above, current);
    }
    above.last().copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_slips() {
        for (one, other, expected) in [
            ("", "", 0),
            ("", "ab", 2),
            ("email", "email", 0),
            ("emial", "email", 1),
            ("emai", "email", 1),
            ("emaail", "email", 1),
            ("enail", "email", 1),
            ("plan", "email", 4),
            ("ab", "ba", 1),
        ] {
            assert_eq!(
                slips(&letters(one), &letters(other)),
                expected,
                "{one} {other}"
            );
            assert_eq!(
                slips(&letters(other), &letters(one)),
                expected,
                "{other} {one}"
            );
        }
    }
}
