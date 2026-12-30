use super::{super::reserved::is_reserved, Finding, Frame, Scanner, made_here::Spelling};
use crate::sql::{Kind, Name, NameReader, Token};

impl Scanner<'_> {
    /// One that no list can miss. `.orders` is the same as `orders` to the server.
    pub(super) fn table_at(&mut self, at: usize) -> Option<Name> {
        let is_variable = |token: &Token| token.kind == Kind::Variable;
        let name = self.name_at(at).map(|(name, _)| name);
        if name.is_none() && !self.tokens.get(at).is_some_and(is_variable) {
            self.scan.findings.insert(Finding::Unknown);
        }
        name
    }

    /// How many tokens it takes.
    pub(super) fn keep_alias(&mut self, at: usize, table: &Name) -> usize {
        let (alias, used) = match self.alias(at) {
            Some((alias, used)) => (Some(alias), used),
            // `update orders … from activity.dbo.orders` changes the one in `activity`.
            None => ((!table.is_plain()).then(|| table.name.clone()), 0),
        };
        if let Some(alias) = alias.filter(|_| self.query_inside.is_none()) {
            self.scan.aliases.push((alias, table.clone()));
        }
        used
    }

    pub(super) fn source(&mut self, at: usize, name: Name) {
        match self.made_here(at, &name) {
            Some(Spelling::Same) => return,
            Some(Spelling::Unclear) => {
                self.scan.maybe_not_there.insert(name.clone());
            }
            None => {}
        }
        self.scan.sources.insert(name);
    }

    /// `from (select …) as a`, and also `from lines(1) a`.
    pub(super) fn name_of_a_query(&mut self, at: usize, name: Name) {
        let place = at - usize::from(self.word_before(at, &["as"]));
        let is_after = place > 0 && self.is_symbol(place - 1, ')');
        if is_after && *self.top() == Frame::Tables && self.query_inside.is_none() {
            self.scan.queries_in_from.insert(name.name);
        }
    }

    /// How many tokens `orders.*` takes. `None` for anything else, and where a table belongs.
    pub(super) fn all_columns(&self, at: usize) -> Option<usize> {
        let star = (at..self.tokens.len()).find(|at| self.is_symbol(*at, '*'))?;
        let table = NameReader {
            source: self.source,
            tokens: self.tokens.get(at..star.checked_sub(1)?)?,
        };
        let (_, used) = table.read()?;
        let is_whole = at + used + 1 == star && self.is_symbol(star - 1, '.');
        let is_table_next = self.frames.last() == Some(&Frame::TableNext);
        (is_whole && !is_table_next).then_some(used + 2)
    }

    pub(super) fn alias(&self, at: usize) -> Option<(String, usize)> {
        let skipped = usize::from(self.is(at, "as"));
        let token = self.tokens.get(at + skipped)?;
        let is_name = match token.kind {
            Kind::Quoted => true,
            Kind::Word => !is_reserved(token.text(self.source)),
            Kind::Variable | Kind::Text | Kind::Number | Kind::Symbol(_) | Kind::Unknown => false,
        };
        let (name, used) = self.name_at(at + skipped).filter(|_| is_name)?;
        Some((name.name, skipped + used))
    }
}
