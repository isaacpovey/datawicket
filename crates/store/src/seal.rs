use std::{collections::HashMap, hash::Hash};

use datawicket_core::seal::Seal;
use serde::Serialize;

use crate::{StoreError, store::Scope};

/// A row that decides what is reached or allowed, after checking its seal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked<T, Id> {
    Trusted(T),
    /// Changed outside the app. Grants nothing and cannot be opened.
    Tampered(Id),
}

impl<T, Id: Copy> Checked<T, Id> {
    pub(crate) fn id(&self, id_of: impl Fn(&T) -> Id) -> Id {
        match self {
            Checked::Trusted(row) => id_of(row),
            Checked::Tampered(id) => *id,
        }
    }
}

/// The app writes one row for each id. Of several, nothing says which one counts, even if all of
/// them were sealed at some time.
pub(crate) fn one_for_each<T, Id: Copy + Eq + Hash>(
    rows: Vec<Checked<T, Id>>,
    id_of: impl Fn(&T) -> Id,
) -> Vec<Checked<T, Id>> {
    let mut copies = HashMap::new();
    for row in &rows {
        *copies.entry(row.id(&id_of)).or_insert(0) += 1;
    }
    let first_of_each = rows.into_iter().filter_map(|row| {
        let id = row.id(&id_of);
        match copies.remove(&id)? {
            1 => Some(row),
            _ => Some(Checked::Tampered(id)),
        }
    });
    first_of_each.collect()
}

/// Someone who can write the file can change its tables, and then SQLite reports a change that left
/// the old rows in place. So each one that takes access away or gives it reads the rows again.
pub(crate) fn require_kept<T: PartialEq, Id: PartialEq>(
    rows: &[Checked<T, Id>],
    written: T,
) -> Result<(), StoreError> {
    let is_kept = rows.contains(&Checked::Trusted(written));
    is_kept.then_some(()).ok_or(StoreError::NotKept)
}

/// The same after deleting the ones that `is_over` says yes to.
pub(crate) fn require_gone<Id>(
    mut left: impl Iterator<Item = Id>,
    is_over: impl Fn(Id) -> bool,
) -> Result<(), StoreError> {
    let is_gone = !left.any(is_over);
    is_gone.then_some(()).ok_or(StoreError::NotKept)
}

impl Scope<'_> {
    /// `content` starts with the table name, so a seal cannot be moved to another table.
    pub(crate) fn seal(&self, content: &impl Serialize) -> Result<Vec<u8>, StoreError> {
        Ok(self.sealer.seal(&serde_json::to_vec(content)?).0)
    }

    pub(crate) fn is_sealed(
        &self,
        content: &impl Serialize,
        seal: &Seal,
    ) -> Result<bool, StoreError> {
        Ok(self.sealer.verify(&serde_json::to_vec(content)?, seal))
    }
}
