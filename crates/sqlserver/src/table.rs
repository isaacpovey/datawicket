use std::collections::BTreeSet;

use crate::{
    connection::{Client, Query, Row},
    encode::{Encoded, text_parameter},
    error::SqlServerError,
    sql::quoted,
};

/// What the server says about a table or view, before a query about its rows is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Table {
    pub id: i64,
    pub sort: Sort,
    /// Those that this user may read.
    pub columns: Vec<TableColumn>,
    pub has_hidden_columns: bool,
    pub primary_key: Vec<String>,
    /// The primary key first, then the other columns that no two rows have in common.
    pub keys: Vec<Vec<String>>,
    /// Why a change can touch fewer rows than it says.
    pub exceptions: Vec<Exception>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exception {
    /// A policy decides who sees which rows.
    Policy,
    /// An index drops new rows that are there already, instead of refusing them.
    DropsDuplicates,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sort {
    View,
    Table,
    /// With triggers that run instead of a change, and so decide what it does.
    TableWithOwnRules,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TableColumn {
    pub name: String,
    pub nullable: bool,
    /// As in a cast, so without the name of an alias.
    pub type_name: String,
    /// `type_name` without its length.
    pub base: String,
    pub collation: Option<String>,
    /// The server fills it in.
    pub is_generated: bool,
}

/// Fills in how the type `t` of `c`, a column or a parameter, is found and written.
pub(crate) fn with_types(sql: &str) -> String {
    sql.replace(
        "{written type}",
        include_str!("table/written_type.sql").trim_end(),
    )
    .replace("{base type}", BASE_TYPE)
}

/// What an alias stands for. `vector` and the types from assemblies say that they are made from
/// other types, which take other conversions.
const BASE_TYPE: &str = "case when t.is_user_defined = 1 and t.is_assembly_type = 0 \
     or t.name = 'sysname' then t.system_type_id else t.user_type_id end";

const NO_VARIANT: SqlServerError =
    SqlServerError::NotEditable("editing a table with a sql_variant");

/// How a value of a type is written and compared.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    /// In the code page of a collation, which does not have every letter.
    NarrowText,
    WideText,
    Bytes,
    /// Without an `=`, or with one that only looks at a part of the value.
    AsText,
    /// Such as `geography`.
    Object,
    Variant,
    Scalar,
}

impl Table {
    /// `None` when there is no such table or view for this user.
    pub(crate) async fn look_up(
        client: &mut Client,
        (schema, name): (Option<&str>, &str),
    ) -> Result<Option<Self>, SqlServerError> {
        let schema = schema.map_or_else(|| Encoded::Null.parameter(), text_parameter);
        let rows = client
            .rows(Query {
                sql: include_str!("table/about.sql").to_owned(),
                parameters: vec![schema, text_parameter(name)],
            })
            .await?;
        let Some(about) = rows.first() else {
            return Ok(None);
        };
        let id = about.integer(0)?;
        let of_table = |sql: &str| Query::of(&sql.replace("{table}", &id.to_string()));
        let columns = client
            .rows(of_table(&with_types(include_str!("table/columns.sql"))))
            .await?;
        let keys = client
            .rows(of_table(include_str!("table/keys.sql")))
            .await?;
        let mut readable = vec![];
        for row in &columns {
            if row.flag(6)? {
                readable.push(column(row)?);
            }
        }
        let is_primary = keys.first().map(|row| row.flag(1)).transpose()?;
        let keys = read_keys(&keys)?;
        let primary_key = keys.first().filter(|_| is_primary == Some(true));
        let exceptions = [
            (about.flag(3)?, Exception::Policy),
            (about.flag(4)?, Exception::DropsDuplicates),
        ];
        let exceptions = exceptions.into_iter().filter(|(is_there, _)| *is_there);
        let exceptions = exceptions.map(|(_, exception)| exception).collect();
        Ok(Some(Self {
            id,
            sort: match (&*about.text(1)?, about.flag(2)?) {
                ("U", false) => Sort::Table,
                ("U", true) => Sort::TableWithOwnRules,
                _ => Sort::View,
            },
            has_hidden_columns: readable.len() < columns.len(),
            columns: readable,
            primary_key: primary_key.cloned().unwrap_or_default(),
            keys,
            exceptions,
        }))
    }

    pub(crate) fn column(&self, name: &str) -> Option<&TableColumn> {
        self.columns.iter().find(|column| column.name == name)
    }

    /// As in a statement, where the case of a name may differ.
    pub(crate) fn named(&self, name: &str) -> Option<&TableColumn> {
        let found = self.columns.iter();
        self.column(name).or_else(|| {
            found
                .clone()
                .find(|column| column.name.eq_ignore_ascii_case(name))
        })
    }

    /// The columns that tell its rows apart and that never are null.
    pub(crate) fn key(&self) -> Option<Vec<&TableColumn>> {
        self.keys.iter().find_map(|key| {
            let columns: Vec<_> = key
                .iter()
                .map(|name| self.column(name))
                .collect::<Option<_>>()?;
            let is_whole = columns
                .iter()
                .all(|column| !column.nullable && column.has_order());
            is_whole.then_some(columns)
        })
    }

    pub(crate) fn is_key(&self, names: &BTreeSet<&String>) -> bool {
        let mut keys = self.keys.iter();
        keys.any(|key| key.iter().collect::<BTreeSet<_>>() == *names)
    }
}

fn column(row: &Row) -> Result<TableColumn, SqlServerError> {
    Ok(TableColumn {
        name: row.text(0)?,
        nullable: row.flag(1)?,
        type_name: row.text(2)?,
        base: row.text(3)?,
        collation: row.optional_text(4)?,
        is_generated: row.flag(5)?,
    })
}

fn read_keys(rows: &[Row]) -> Result<Vec<Vec<String>>, SqlServerError> {
    let columns = rows
        .iter()
        .map(|row| Ok((row.integer(0)?, row.text(2)?)))
        .collect::<Result<Vec<_>, SqlServerError>>()?;
    let keys = columns
        .chunk_by(|(left, _), (right, _)| left == right)
        .map(|key| key.iter().map(|(_, name)| name.clone()).collect());
    Ok(keys.collect())
}

impl TableColumn {
    pub(crate) fn quoted(&self) -> String {
        quoted(&self.name)
    }

    fn family(&self) -> Family {
        match self.base.as_str() {
            "varchar" | "char" | "text" => Family::NarrowText,
            "nvarchar" | "nchar" | "ntext" => Family::WideText,
            "varbinary" | "binary" | "image" | "timestamp" => Family::Bytes,
            "xml" | "json" | "vector" => Family::AsText,
            "geography" | "geometry" | "hierarchyid" => Family::Object,
            "sql_variant" => Family::Variant,
            _ => Family::Scalar,
        }
    }

    /// Whether `order by` and `<` take it, and its value can be sent back.
    pub(crate) fn has_order(&self) -> bool {
        match self.family() {
            Family::NarrowText | Family::WideText | Family::Bytes => {
                !["text", "ntext", "image"].contains(&&*self.base)
            }
            Family::Object => self.base == "hierarchyid",
            Family::AsText | Family::Variant => false,
            Family::Scalar => true,
        }
    }

    /// The value in a parameter, as this type. Something too long is cut off.
    pub(crate) fn converted(&self, parameter: &str) -> String {
        let collation = match (self.family(), &self.collation) {
            (Family::NarrowText, Some(collation)) => format!(" collate {collation}"),
            _ => String::new(),
        };
        let type_name = match self.base.as_str() {
            "timestamp" => "binary(8)",
            _ => &self.type_name,
        };
        format!("convert({type_name}, {parameter}{collation})")
    }

    /// For storing. The server refuses text and bytes that are too long only when nothing
    /// converts them first.
    pub(crate) fn assigned(&self, parameter: &str) -> Result<String, SqlServerError> {
        Ok(match self.family() {
            // It would take the type of the parameter instead of the one it had.
            Family::Variant => return Err(NO_VARIANT),
            Family::NarrowText | Family::WideText | Family::Bytes => parameter.to_owned(),
            Family::AsText | Family::Object | Family::Scalar => self.converted(parameter),
        })
    }

    /// True when the column cannot hold a letter of the text, and the server would store a `?`.
    pub(crate) fn loses_letters(&self, parameter: &str) -> Option<String> {
        let collation = self.collation.as_ref()?;
        (self.family() == Family::NarrowText).then(|| {
            format!(
                "convert(varbinary(max), convert(nvarchar(max), convert(varchar(max), \
                 {parameter} collate {collation}))) <> convert(varbinary(max), convert(nvarchar(max), {parameter}))"
            )
        })
    }

    /// True while the column still holds exactly the value in the parameter, which is not null. `=` is not
    /// enough. It calls `'a'`, `'A'` and `'a '` equal, and `xml` has none.
    pub(crate) fn is_unchanged(&self, parameter: &str) -> Result<String, SqlServerError> {
        let column = self.quoted();
        let converted = self.converted(parameter);
        // To the server, bytes are also equal when one has more zeros at the end.
        let same_bytes = |left: &str, right: &str| {
            format!(
                "convert(varbinary(max), {left}) = convert(varbinary(max), {right}) \
                 and datalength({left}) = datalength({right})"
            )
        };
        let text = |value: &str| format!("convert(nvarchar(max), {value})");
        Ok(match self.family() {
            Family::NarrowText if self.base == "text" => same_bytes(
                &format!("convert(varchar(max), {column})"),
                &format!("convert(varchar(max), {converted})"),
            ),
            Family::WideText if self.base == "ntext" => {
                same_bytes(&text(&column), &text(parameter))
            }
            Family::NarrowText | Family::WideText => same_bytes(&column, &converted),
            Family::Bytes | Family::Object => same_bytes(&column, parameter),
            Family::AsText => same_bytes(&text(&column), &text(&converted)),
            // `=` takes the same moment in two time zones for equal.
            Family::Scalar if self.base == "datetimeoffset" => {
                format!("{} = {}", text(&column), text(&converted))
            }
            Family::Scalar => format!("{column} = {converted}"),
            Family::Variant => return Err(NO_VARIANT),
        })
    }
}
