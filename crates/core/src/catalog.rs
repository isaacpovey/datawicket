use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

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
    pub estimated_rows: Option<u64>,
    pub size_bytes: Option<u64>,
    pub comment: Option<String>,
    pub fields: Vec<Field>,
    /// `None` when the server did not say, for example to a user who may not know.
    pub indexes: Option<Vec<Index>>,
    pub relations: Vec<Relation>,
    pub constraints: Vec<Constraint>,
    /// Set when fields were inferred from a sample instead of declared.
    pub sampled_documents: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Nested BSON fields have more than one part: `["shipping", "country"]`.
    pub path: Vec<String>,
    pub path_kind: PathKind,
    /// Postgres always has one entry with a share of 1.0. Mongo can have several.
    pub types: Vec<TypeShare>,
    pub nullable: bool,
    pub default: Option<String>,
    pub in_primary_key: bool,
    /// How many of the sampled documents have it, from 0.0 to 1.0. One that has it several times,
    /// in an array, counts once.
    pub presence: f64,
    pub mixed: Option<MixedTypes>,
    pub examples: Vec<Value>,
    /// Of the numbers and dates in a sample.
    pub range: Option<ValueRange>,
    /// Labels of a Postgres enum.
    pub allowed_values: Vec<String>,
    pub comment: Option<String>,
}

/// In the order that the server sorts by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValueRange {
    pub smallest: Value,
    pub largest: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeShare {
    pub name: String,
    pub share: f64,
}

/// What a path in a sample leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    OneField,
    /// A `*` in it stands for names that differ in each document, such as the ids of a map. To a
    /// server that is a field with this name.
    MergedNames,
}

/// Types in a sample that the server does not compare with each other, so that a search for one of
/// them misses documents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixedTypes {
    /// What most documents have. `number` stands for every type of number, and `string` for
    /// `symbol` too.
    pub usual: String,
    /// What the documents have that a search for the usual type misses.
    pub others: Vec<String>,
    /// How many of the sampled documents those are, from 0.0 to 1.0.
    pub missed: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub name: String,
    pub definition: String,
    /// What it is on, and what is special about it besides what it enforces:
    /// `gin (note gin_trgm_ops)`.
    pub summary: String,
    pub keys: Vec<IndexKey>,
    pub enforces: Option<Enforces>,
    /// Whether the server uses it for queries. Not when it is hidden, or was never finished.
    pub usable: bool,
    /// Whether it leaves out what its filter does not match. Only a query with the same condition
    /// can use it then.
    pub partial: bool,
    pub size_bytes: Option<u64>,
    pub scans: Option<Scans>,
}

/// What an index refuses, whether or not a query uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Enforces {
    UniqueValues,
    /// Rows that an exclusion constraint does not allow together.
    Exclusion,
}

/// What a part of an index is on. Paths are joined with dots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexKey {
    Field(String),
    Expression,
    /// The words in these fields, or in all fields when there are none here. Only a search for
    /// words uses an index with this, also for its other parts.
    Text(Vec<String>),
    /// Every field, or only the ones in `only`, without the ones in `except`. Each stands for
    /// everything inside it too.
    Wildcard {
        only: Vec<String>,
        except: Vec<String>,
    },
}

/// How often a query used an index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scans {
    pub count: u64,
    /// When the server last started to count. Not every server knows.
    pub since: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relation {
    pub name: String,
    pub source: RelationSource,
    pub from: ObjectRef,
    pub from_fields: Vec<String>,
    pub to: ObjectRef,
    pub to_fields: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationSource {
    /// The server keeps to it.
    Declared,
    /// Names and sampled values suggest it.
    Guessed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Constraint {
    pub name: String,
    pub definition: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompletionData {
    /// The schemas whose objects need no schema in front, in the order they are searched.
    pub search_path: Vec<String>,
    pub objects: Vec<CompletionObject>,
    pub relations: Vec<Relation>,
    pub functions: Vec<FunctionSignature>,
    /// Without the ones that come with the server, but with those that no query can call.
    pub own_functions: Vec<ObjectRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletionObject {
    pub object: ObjectRef,
    pub fields: Vec<Field>,
    /// Set when fields were inferred from a sample instead of declared.
    pub sampled_documents: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionSignature {
    pub name: String,
    pub arguments: String,
    pub returns: String,
}
