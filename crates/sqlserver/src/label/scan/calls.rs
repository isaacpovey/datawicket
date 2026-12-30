use super::{Finding, Frame, Scanner};
use crate::{
    label::{
        words::{ONLY_READ, SYSTEM_ONLY_READ, TYPES_WITH_FUNCTIONS, is_in},
        world::is_system,
    },
    sql::{Kind, Name},
};

impl Scanner<'_> {
    /// `geography::Point(…)`, or a property. Both run what an assembly has for them.
    pub(super) fn is_member_of_a_type(&self, at: usize) -> bool {
        at > 1 && self.is_symbol(at - 1, ':') && self.is_symbol(at - 2, ':')
    }

    pub(super) fn member(&mut self, at: usize) {
        if !self.is_of_a_known_type(at) {
            self.scan.findings.insert(Finding::UnknownFunction);
        }
    }

    pub(super) fn call(&mut self, (at, is_table): (usize, bool), name: Name) {
        if name.is_plain() && self.is_method(at) {
            self.scan.findings.insert(Finding::Method);
            return;
        }
        if is_system(&name) {
            if !is_in(SYSTEM_ONLY_READ, &name.name) {
                self.scan.findings.insert(Finding::UnknownFunction);
            }
            return;
        }
        if !name.is_plain() {
            self.scan.functions.insert(name);
            return;
        }
        if self.is_alias_with_columns(at) {
            self.name_of_a_query(at, name);
            return;
        }
        let is_defined = self.made_here.iter().any(|made| made.defined_at == at);
        let is_word = self.tokens[at].kind == Kind::Word;
        if is_word && name.name.eq_ignore_ascii_case("changetable") {
            // `changetable(changes orders, 0)`
            let table = self.table_at(at + 3);
            self.scan.sources.extend(table);
        }
        if is_defined {
            return;
        }
        if !(is_word && is_in(ONLY_READ, &name.name)) {
            self.scan.functions.insert(name);
        } else if is_table {
            // `from product (nolock)`, or someone's own `label(1)`.
            self.scan.maybe_not_there.insert(name.clone());
            self.scan.sources.insert(name);
        }
    }

    /// Not with a schema, which is someone's own type.
    fn is_of_a_known_type(&self, at: usize) -> bool {
        let Some(place) = at.checked_sub(3) else {
            return false;
        };
        let has_schema = place > 0 && self.is_symbol(place - 1, '.');
        !has_schema && is_in(TYPES_WITH_FUNCTIONS, self.text(place))
    }

    /// `(select …).value(…)`, or a method of what a method gave. Neither `select .dbo.tax(1)` nor
    /// `top (1) .dbo.tax(1)` is one, but only the schema tells the second one apart.
    fn is_method(&self, at: usize) -> bool {
        let Some(value) = at.checked_sub(2).filter(|_| self.is_symbol(at - 1, '.')) else {
            return false;
        };
        self.is_symbol(value, ')') || self.tokens[value].kind == Kind::Variable
    }

    /// `from (values (1)) a (id)`. Elsewhere, a function can follow a `)`, as in `top (1) f(1)`.
    fn is_alias_with_columns(&self, at: usize) -> bool {
        let follows = self.word_before(at, &["as"]) || (at > 0 && self.is_symbol(at - 1, ')'));
        follows && self.frames.last() == Some(&Frame::Tables)
    }
}
