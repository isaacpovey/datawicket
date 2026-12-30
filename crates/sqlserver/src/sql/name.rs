use super::lexer::{Kind, Token};
use crate::label::is_reserved;

/// `server.database.schema.name`, of which only the last part must be there.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Name {
    pub server: Option<String>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub name: String,
}

impl Name {
    pub(crate) fn is_temporary(&self) -> bool {
        self.name.starts_with('#')
    }

    /// Whether it has only one part, so that it can be an alias.
    pub(crate) fn is_plain(&self) -> bool {
        self.schema.is_none() && self.database.is_none() && self.server.is_none()
    }

    /// As in the source, without the quotes.
    pub(crate) fn shown(&self) -> String {
        let schema = match (&self.schema, &self.database) {
            (None, Some(_)) => Some(""),
            (schema, _) => schema.as_deref(),
        };
        [
            self.server.as_deref(),
            self.database.as_deref(),
            schema,
            Some(&*self.name),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(".")
    }

    /// For `object_id`, which looks in the database that it is asked in.
    pub(crate) fn in_database(&self) -> String {
        match &self.schema {
            Some(schema) => format!("{}.{}", quoted(schema), quoted(&self.name)),
            None => quoted(&self.name),
        }
    }
}

pub(crate) fn quoted(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// For a name that a person will read, and that the server must still understand.
pub(crate) fn quoted_if_needed(name: &str) -> String {
    let mut letters = name.chars();
    let starts_well = letters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_');
    let is_plain =
        starts_well && letters.all(|other| other.is_ascii_alphanumeric() || other == '_');
    match is_plain && !is_reserved(name) {
        true => name.to_owned(),
        false => quoted(name),
    }
}

pub(crate) fn text_literal(text: &str) -> String {
    let national = if text.is_ascii() { "" } else { "N" };
    format!("{national}'{}'", text.replace('\'', "''"))
}

/// Reads a name from the start of some tokens.
pub(crate) struct NameReader<'a> {
    pub source: &'a str,
    pub tokens: &'a [Token],
}

impl NameReader<'_> {
    /// The name, and how many tokens it takes.
    pub(crate) fn read(&self) -> Option<(Name, usize)> {
        let mut parts = vec![Some(self.part(0)?)];
        let mut used = 1;
        while self.is_dot(used) {
            used += 1;
            // `database..name`
            if self.is_dot(used) {
                parts.push(None);
                continue;
            }
            parts.push(Some(self.part(used)?));
            used += 1;
        }
        let mut parts = parts.into_iter().rev();
        let name = Name {
            name: parts.next()??,
            schema: parts.next().flatten(),
            database: parts.next().flatten(),
            server: parts.next().flatten(),
        };
        parts.next().is_none().then_some((name, used))
    }

    fn is_dot(&self, at: usize) -> bool {
        self.tokens
            .get(at)
            .is_some_and(|token| token.is_symbol('.'))
    }

    fn part(&self, at: usize) -> Option<String> {
        let token = self.tokens.get(at)?;
        let text = token.text(self.source);
        match token.kind {
            Kind::Word => Some(text.to_owned()),
            Kind::Quoted => {
                let close = text.chars().next_back()?;
                let inner = text.get(1..text.len() - 1)?;
                Some(inner.replace(&format!("{close}{close}"), &close.to_string()))
            }
            Kind::Variable | Kind::Text | Kind::Number | Kind::Symbol(_) | Kind::Unknown => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::tokens;

    #[test]
    fn parts_of_a_name() {
        for (source, shown, used) in [
            ("orders o", "orders", 1),
            ("dbo.orders", "dbo.orders", 3),
            ("shop..orders", "shop..orders", 4),
            ("[a]]b].\"c\"\"d\"", "a]b.c\"d", 3),
            ("far.shop.dbo.orders", "far.shop.dbo.orders", 7),
        ] {
            let tokens = tokens(source);
            let reader = NameReader {
                source,
                tokens: &tokens,
            };
            let (name, length) = reader.read().unwrap();
            assert_eq!((name.shown().as_str(), length), (shown, used), "{source}");
        }
    }

    #[test]
    fn quotes_are_written_twice() {
        assert_eq!(quoted("a]b"), "[a]]b]");
        assert_eq!(text_literal("it's"), "'it''s'");
        assert_eq!(text_literal("é"), "N'é'");
    }
}
