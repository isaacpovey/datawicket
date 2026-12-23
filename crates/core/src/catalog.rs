use serde::{Deserialize, Serialize};

use crate::value::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    Database,
    Schema,
    Table,
    View,
    MaterializedView,
    Function,
    Type,
    Collection,
}

/// `["shop", "public", "orders"]` for Postgres, `["activity", "carts"]` for Mongo.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ObjectRef {
    pub kind: ObjectKind,
    pub path: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogObject {
    pub object: ObjectRef,
    pub estimated_rows: Option<u64>,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectDetail {
    pub object: ObjectRef,
    pub fields: Vec<Field>,
    pub indexes: Vec<Index>,
    pub relations: Vec<Relation>,
    pub constraints: Vec<Constraint>,
    /// Set when fields were inferred from a sample instead of declared.
    pub sampled_documents: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Nested BSON fields have more than one part: `["shipping", "country"]`.
    pub path: Vec<String>,
    /// Postgres always has one entry with a share of 1.0. Mongo can have several.
    pub types: Vec<TypeShare>,
    pub nullable: bool,
    pub default: Option<String>,
    pub in_primary_key: bool,
    /// Share of sampled documents that have the field, from 0.0 to 1.0.
    pub presence: f64,
    pub examples: Vec<Value>,
    /// Labels of a Postgres enum.
    pub allowed_values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeShare {
    pub name: String,
    pub share: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub name: String,
    pub definition: String,
    pub unique: bool,
    pub size_bytes: Option<u64>,
    /// Since the server last reset its statistics.
    pub scans: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relation {
    pub name: String,
    pub from: ObjectRef,
    pub from_fields: Vec<String>,
    pub to: ObjectRef,
    pub to_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Constraint {
    pub name: String,
    pub definition: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompletionData {
    pub objects: Vec<CompletionObject>,
    pub relations: Vec<Relation>,
    pub functions: Vec<FunctionSignature>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletionObject {
    pub object: ObjectRef,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionSignature {
    pub name: String,
    pub arguments: String,
    pub returns: String,
}
