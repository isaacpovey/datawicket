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
