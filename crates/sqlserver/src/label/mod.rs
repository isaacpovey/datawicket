//! Says what a statement will do, from its text and from what its names stand for.
//!
//! A query is a [`Risk::Read`] only if every keyword in it is one that a query can have. In
//! T-SQL, the keywords that change something are reserved, so none of them is a name unless it
//! has quotes. Everything that is not known to be harmless gets a higher label.

mod change;
mod lookup;
mod reserved;
mod scan;
mod schema;
mod words;
mod world;

#[cfg(test)]
pub(crate) mod table;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use datawicket_core::{
    operation::{Operation, Risk, Trait},
    text::escape_controls,
};

pub(crate) use self::world::World;
pub(crate) use self::{
    lookup::learn,
    reserved::is_reserved,
    words::{depends_on_the_moment, is_changing},
};
use self::{
    scan::{Finding, Scan, Scanner},
    world::Certainty,
};
use crate::{
    connection::Client,
    error::SqlServerError,
    sql::{Kind, Name, NameReader, Statement, Token, statements},
};

const NOT_UNDERSTOOD: &str = "run SQL that DataWicket cannot read";

/// A statement with what its text says.
pub(crate) struct Parsed<'a> {
    source: &'a str,
    pub start: usize,
    range: std::ops::Range<usize>,
    tokens: Vec<Token>,
    is_batch: bool,
    scan: Scan,
    /// The table that a statement changes, or what it calls that table.
    target: Option<Name>,
}

/// Before the names are known.
struct Verdict {
    summary: String,
    risk: Risk,
    traits: BTreeSet<Trait>,
    names: Vec<Name>,
}

impl Verdict {
    fn high(summary: String, traits: &[Trait]) -> Self {
        Self {
            summary,
            risk: Risk::High,
            traits: traits.iter().copied().collect(),
            names: vec![],
        }
    }
}

impl<'a> Parsed<'a> {
    pub(crate) fn new(source: &'a str, statement: Statement) -> Self {
        let Statement {
            range,
            tokens,
            is_batch,
        } = statement;
        let target = change::target((source, &tokens)).filter(|_| !is_batch);
        let without_target: Vec<_> = match &target {
            Some((_, place)) => [&tokens[..place.start], &tokens[place.end..]].concat(),
            None => tokens.clone(),
        };
        let scan = Scanner::scan((source, &without_target));
        Self {
            source,
            start: range.start,
            range,
            tokens,
            is_batch,
            scan,
            target: target.map(|(name, _)| name),
        }
    }

    fn names(&self) -> BTreeSet<Name> {
        let named = self.scan.sources.iter().chain(&self.scan.functions);
        let changed = match &*self.word(0) {
            "create" | "alter" | "drop" | "truncate" => {
                let (kind, at) = self.kind_of_object();
                self.changed_tables((&kind, at))
            }
            _ => vec![],
        };
        let named = named.chain(&self.scan.filled).chain(&self.target);
        named.cloned().chain(changed).collect()
    }

    pub(crate) fn label(&self, world: &World) -> Operation {
        let mut verdict = self.verdict(world);
        if self.drops_database() {
            verdict.risk = Risk::High;
            verdict.traits.insert(Trait::DropsDatabase);
        }
        let used = self.scan.functions.iter();
        let used = used.filter(|name| world.is_table_or_view(name));
        let named = self.tables(world).chain(used).chain(&verdict.names);
        let objects: BTreeSet<_> = named
            .filter(|name| !name.is_temporary() && !world::is_system(name))
            .map(|name| world.object(name))
            .collect();
        Operation {
            summary: escape_controls(&verdict.summary)
                .replace('\n', "\\n")
                .replace('\t', "\\t"),
            source: self
                .source
                .get(self.range.clone())
                .unwrap_or_default()
                .to_owned(),
            risk: verdict.risk,
            objects: objects.into_iter().collect(),
            traits: verdict.traits,
        }
    }

    fn tables(&self, world: &World) -> impl Iterator<Item = &Name> {
        self.scan.sources.iter().filter(|name| {
            !self.scan.maybe_not_there.contains(name) || world.is_table_or_view(name)
        })
    }

    fn verdict(&self, world: &World) -> Verdict {
        if self.scan.findings.contains(&Finding::Unknown) {
            return Verdict::high(NOT_UNDERSTOOD.to_owned(), &[Trait::NotUnderstood]);
        }
        if self.is_batch {
            return match self.scan.other_words.as_slice() {
                [] => self.read(world),
                _ => self.script(),
            };
        }
        let verb = self.word(self.verb_at());
        match &*verb {
            "select" | "print" => self.read(world),
            "set" | "declare" if self.is_variable(1) => self.read(world),
            "" if self
                .tokens
                .get(self.verb_at())
                .is_some_and(|token| token.is_symbol('(')) =>
            {
                self.read(world)
            }
            "insert" | "update" | "delete" | "merge" => self.change((&verb, world)),
            "create" | "alter" | "drop" | "truncate" => self.schema(&verb),
            _ => self.other(&verb),
        }
    }

    /// Of `with … update t`, the place of `update`.
    fn verb_at(&self) -> usize {
        if self.word(0) != "with" {
            return 0;
        }
        let mut depth = 0_usize;
        for (at, token) in self.tokens.iter().enumerate() {
            let follows = at > 0 && self.tokens[at - 1].is_symbol(')');
            if depth == 0 && follows && token.is_symbol('(') {
                // `with a as (…) (select …)`
                return at;
            }
            if token.is_symbol('(') {
                depth += 1;
            } else if token.is_symbol(')') {
                depth = depth.saturating_sub(1);
            }
            let starts = ["select", "insert", "update", "delete", "merge"];
            if depth == 0 && starts.contains(&&*self.word(at)) {
                return at;
            }
        }
        0
    }

    /// In lower case, and empty for anything but a word.
    fn word(&self, at: usize) -> String {
        let token = self.tokens.get(at);
        let word = token.filter(|token| token.kind == Kind::Word);
        word.map_or_else(String::new, |word| {
            word.text(self.source).to_ascii_lowercase()
        })
    }

    fn is_variable(&self, at: usize) -> bool {
        let token = self.tokens.get(at);
        token.is_some_and(|token| token.kind == Kind::Variable)
    }

    fn name_at(&self, at: usize) -> Option<(Name, usize)> {
        NameReader {
            source: self.source,
            tokens: self.tokens.get(at..)?,
        }
        .read()
    }

    fn read(&self, world: &World) -> Verdict {
        let first = self.tables(world).find(|name| !name.is_temporary());
        let into = self.scan.other_words.iter().all(|word| word == "into");
        if !self.starts_only_reads() || !into {
            return self.script();
        }
        if !self.scan.other_words.is_empty() {
            return self.select_into();
        }
        let certainty = world.effects((&self.scan, &[])).certainty;
        // Someone's own `label(1)`, which could also have come with the server.
        let mut own = self.scan.maybe_not_there.iter();
        let own = own.find(|name| world.found(name).is_some() && !world.is_table_or_view(name));
        let summary = match (first, self.scan.functions.first().or(own)) {
            (_, Some(function)) if certainty == Certainty::MayDoAnything => {
                format!("call {}", function.shown())
            }
            (Some(table), _) => format!("select from {}", table.shown()),
            (None, _) => "select".to_owned(),
        };
        self.with_effects((
            Verdict {
                summary,
                risk: Risk::Read,
                traits: BTreeSet::new(),
                names: vec![],
            },
            world,
        ))
    }

    fn with_effects(&self, (mut verdict, world): (Verdict, &World)) -> Verdict {
        let effects = world.effects((&self.scan, &verdict.names));
        if effects.changes {
            verdict.risk = verdict.risk.max(Risk::Change);
        }
        match effects.certainty {
            Certainty::OnlyReads => {}
            Certainty::Unclear => {
                verdict.traits.insert(Trait::HiddenEffects);
            }
            Certainty::MayDoAnything => {
                verdict.risk = Risk::High;
                verdict.traits.insert(Trait::HiddenEffects);
            }
        }
        verdict
    }

    fn select_into(&self) -> Verdict {
        let place = (0..self.tokens.len()).find(|at| self.word(*at) == "into");
        let name = place.and_then(|at| self.name_at(at + 1));
        let Some((name, _)) = name else {
            return self.script();
        };
        Verdict {
            names: vec![name.clone()],
            ..Verdict::high(
                format!("create table {}", name.shown()),
                &[Trait::ChangesSchema],
            )
        }
    }

    /// After a `;`, a statement can start with a word that is not reserved, such as `throw`, or
    /// with the name of a procedure.
    fn starts_only_reads(&self) -> bool {
        let is_start = |at: &usize| {
            at.checked_sub(1)
                .is_none_or(|before| self.tokens[before].is_symbol(';'))
        };
        let mut starts = (0..self.tokens.len()).filter(is_start);
        starts.all(|at| {
            let known = ["select", "with", "declare", "set", "print", "insert"];
            known.contains(&&*self.word(at))
                || self.tokens[at].is_symbol('(')
                || self.tokens[at].is_symbol(';')
        })
    }

    /// Several statements that belong together, and do more than read.
    fn script(&self) -> Verdict {
        let has = |words: &[&str]| {
            let mut found = self.scan.other_words.iter();
            found.any(|word| words.contains(&&**word))
        };
        let mut traits = vec![Trait::NotUnderstood];
        if has(&["exec", "execute"]) {
            traits.push(Trait::HiddenEffects);
        }
        if has(&["alter", "create", "drop", "truncate"]) {
            traits.push(Trait::ChangesSchema);
        }
        Verdict::high("run a script".to_owned(), &traits)
    }

    fn drops_database(&self) -> bool {
        (0..self.tokens.len()).any(|at| {
            let drops = matches!(&*self.word(at), "drop" | "restore");
            drops && self.word(at + 1) == "database"
        })
    }

    fn other(&self, verb: &str) -> Verdict {
        let second = self.word(1);
        match verb {
            "begin" if matches!(&*second, "tran" | "transaction") => {
                Verdict::high("begin a transaction".to_owned(), &[])
            }
            "commit" | "rollback" | "save" => Verdict::high(verb.to_owned(), &[]),
            "set" => Verdict::high(format!("set {second}"), &[]),
            "use" => Verdict::high("use another database".to_owned(), &[]),
            "grant" | "revoke" | "deny" => Verdict::high(format!("{verb} rights"), &[]),
            "exec" | "execute" if second == "as" => {
                Verdict::high("act as another user".to_owned(), &[])
            }
            "exec" | "execute" => self.procedure(1),
            "declare" | "if" | "while" | "begin" | "goto" | "return" | "with" => self.script(),
            _ if words::is_in(words::NOT_IN_A_READ, verb) => {
                let summary = format!("{verb} {second}");
                Verdict::high(summary.trim_end().to_owned(), &[Trait::HiddenEffects])
            }
            _ => self.procedure(0),
        }
    }

    fn procedure(&self, at: usize) -> Verdict {
        // `exec @result = archive`
        let at = if self.is_variable(at) { at + 2 } else { at };
        let summary = match self.name_at(at) {
            Some((name, _)) => format!("call {}", name.shown()),
            None => "run a script".to_owned(),
        };
        Verdict::high(summary, &[Trait::HiddenEffects])
    }
}

/// For a query of ours.
pub(crate) async fn label_one(
    client: &mut Client,
    source: &str,
) -> Result<Operation, SqlServerError> {
    let statements = statements(source).into_iter();
    let parsed: Vec<_> = statements
        .map(|statement| Parsed::new(source, statement))
        .collect();
    let world = learn(client, &parsed).await?;
    let first = parsed.first().ok_or(SqlServerError::UnexpectedAnswer)?;
    Ok(first.label(&world))
}
