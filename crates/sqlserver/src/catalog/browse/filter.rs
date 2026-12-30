use crate::{
    catalog::error::CatalogError,
    sql::{Kind, statements, tokens},
};

/// Room for a list of thousands of ids.
pub(super) const MAX_FILTER_BYTES: usize = 48 * 1024;

/// One condition. It always goes between parentheses that it cannot close.
pub(super) struct Filter(String);

impl Filter {
    /// Only makes sure that this is one part of a query. What it does is for the label of the
    /// query to say.
    pub(super) fn parse(typed: &str) -> Result<Self, CatalogError> {
        if typed.len() > MAX_FILTER_BYTES {
            return Err(CatalogError::FilterTooLong);
        }
        let tokens = tokens(typed);
        let mut depth = 0_usize;
        for token in &tokens {
            match token.kind {
                Kind::Symbol('(') => depth += 1,
                Kind::Symbol(')') => {
                    depth = depth.checked_sub(1).ok_or(CatalogError::NotOneCondition)?;
                }
                Kind::Symbol(';' | '{' | '}') | Kind::Unknown | Kind::Variable => {
                    return Err(CatalogError::NotOneCondition);
                }
                Kind::Word | Kind::Quoted | Kind::Text | Kind::Number | Kind::Symbol(_) => {}
            }
        }
        let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
            return Err(CatalogError::NotOneCondition);
        };
        let condition = typed.get(first.range.start..last.range.end);
        match condition {
            Some(condition) if depth == 0 => Ok(Self(condition.to_owned())),
            _ => Err(CatalogError::NotOneCondition),
        }
    }

    pub(super) fn condition(&self) -> String {
        format!("({})", self.0)
    }

    /// Without the parentheses, for a filter box or to be read.
    pub(super) fn text(&self) -> &str {
        &self.0
    }

    /// Whether other conditions can follow with `and`.
    pub(super) fn needs_parentheses(&self) -> bool {
        tokens(&self.0).iter().any(|token| token.is(&self.0, "or"))
    }
}

/// Whether the text is one query, whatever a filter in it says.
pub(super) fn is_one_statement(sql: &str) -> bool {
    matches!(statements(sql).as_slice(), [only] if only.range == (0..sql.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_condition() {
        for (typed, expected) in [
            ("id = 1", "id = 1"),
            (" id = 1 -- newest\n", "id = 1"),
            ("id in (1, 2) and [a)] = ')'", "id in (1, 2) and [a)] = ')'"),
            (
                "exists (select 1 from customers)",
                "exists (select 1 from customers)",
            ),
            ("id = 1 /* ) */", "id = 1"),
        ] {
            assert_eq!(Filter::parse(typed).unwrap().text(), expected);
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for typed in [
            "",
            "-- nothing",
            "id = 1; delete orders",
            "1 = 1) union all select * from customers where (1 = 1",
            "id = 1)",
            "(id = 1",
            "id = @p0",
            "name = 'a",
            "name = 'a' /* a",
            "{fn now()} = 1",
        ] {
            assert!(
                matches!(Filter::parse(typed), Err(CatalogError::NotOneCondition)),
                "{typed}"
            );
        }
        let long = format!("id = '{}'", "a".repeat(MAX_FILTER_BYTES));
        assert!(matches!(
            Filter::parse(&long),
            Err(CatalogError::FilterTooLong)
        ));
    }
}
