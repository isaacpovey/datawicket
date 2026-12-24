use std::collections::BTreeMap;

use datawicket_core::catalog::MixedTypes;
use mongodb::bson::spec::ElementType;

use super::values::{share, type_name};

const BITS: u16 = 64;

/// The documents of a sample that something is in, as one bit for each. Unlike a count, two of
/// these can become one without counting a document twice.
#[derive(Default)]
pub(super) struct Seen(Vec<u64>);

/// In which documents the types of a field are, without the ones that hold nothing. Types that
/// the server compares with each other are one.
#[derive(Default)]
pub(super) struct Families(BTreeMap<&'static str, Seen>);

impl Seen {
    pub(super) fn add(&mut self, document: u16) {
        let word = usize::from(document / BITS);
        if self.0.len() <= word {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1 << (document % BITS);
    }

    pub(super) fn merge(&mut self, other: &Self) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (mine, its) in self.0.iter_mut().zip(&other.0) {
            *mine |= its;
        }
    }

    pub(super) fn count(&self) -> u32 {
        self.0.iter().map(|bits| bits.count_ones()).sum()
    }

    fn without(&self, other: &Self) -> Self {
        let others = other.0.iter().copied().chain(std::iter::repeat(0));
        let left = self.0.iter().zip(others).map(|(bits, its)| bits & !its);
        Self(left.collect())
    }

    fn meets(&self, other: &Self) -> bool {
        self.0
            .iter()
            .zip(&other.0)
            .any(|(bits, its)| bits & its != 0)
    }
}

impl Families {
    pub(super) fn add(&mut self, kind: ElementType, document: u16) {
        let family = match type_name(kind) {
            "null" | "undefined" => return,
            "int" | "long" | "double" | "decimal" => "number",
            "symbol" => "string",
            other => other,
        };
        self.0.entry(family).or_default().add(document);
    }

    pub(super) fn merge(&mut self, other: Self) {
        for (family, seen) in other.0 {
            self.0.entry(family).or_default().merge(&seen);
        }
    }

    pub(super) fn mixed(&self, documents: u32) -> Option<MixedTypes> {
        let (usual, found) = self.0.iter().max_by_key(|(_, seen)| seen.count())?;
        let mut all = Seen::default();
        self.0.values().for_each(|seen| all.merge(seen));
        let missed = all.without(found);
        let others = self.0.iter().filter(|(_, seen)| seen.meets(&missed));
        let others: Vec<_> = others.map(|(family, _)| (*family).to_owned()).collect();
        (!others.is_empty()).then(|| MixedTypes {
            usual: (*usual).to_owned(),
            others,
            missed: share(missed.count(), documents),
        })
    }
}
