use datawicket_core::operation::Trait;

use super::{Parsed, Verdict};
use crate::sql::Name;

impl Parsed<'_> {
    pub(super) fn schema(&self, verb: &str) -> Verdict {
        let (kind, at) = self.kind_of_object();
        let first = self.name_at(at);
        let summary = match &first {
            Some((name, _)) => format!("{verb} {kind} {}", name.shown()),
            None => format!("{verb} {kind}"),
        };
        let mut traits = vec![Trait::ChangesSchema];
        // What a procedure or trigger does is not looked at.
        if self.has_a_body(&kind) {
            traits.push(Trait::HiddenEffects);
        }
        Verdict {
            names: self.changed_tables((&kind, at)),
            ..Verdict::high(summary.trim_end().to_owned(), &traits)
        }
    }

    fn has_a_body(&self, kind: &str) -> bool {
        matches!(kind, "proc" | "procedure" | "trigger" | "function")
            && self.tokens.iter().any(|token| token.is(self.source, "as"))
    }

    /// `table`, `index` and so on, and where the name after it starts.
    pub(super) fn kind_of_object(&self) -> (String, usize) {
        let mut at = 1;
        if self.word(at) == "or" {
            at += 2;
        }
        while matches!(
            &*self.word(at),
            "unique" | "clustered" | "nonclustered" | "columnstore" | "external"
        ) {
            at += 1;
        }
        let kind = self.word(at);
        at += 1;
        if self.word(at) == "if" {
            at += 2;
        }
        (kind, at)
    }

    fn list_of_names(&self, start: usize) -> Vec<Name> {
        let mut names = vec![];
        let mut at = start;
        while let Some((name, used)) = self.name_at(at) {
            names.push(name);
            at += used + 1;
            let separator = self.tokens.get(at - 1);
            if separator.is_none_or(|next| !next.is_symbol(',')) {
                break;
            }
        }
        names
    }

    pub(super) fn changed_tables(&self, (kind, at): (&str, usize)) -> Vec<Name> {
        match kind {
            "table" | "view" => self.list_of_names(at),
            "index" | "trigger" | "statistics" => {
                let on = (at..self.tokens.len()).find(|at| self.word(*at) == "on");
                let name = on.and_then(|on| self.name_at(on + 1));
                name.into_iter().map(|(name, _)| name).collect()
            }
            _ => vec![],
        }
    }
}
