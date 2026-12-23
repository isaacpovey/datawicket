use datawicket_core::operation::{Risk, Trait};
use pg_query::{
    Node, NodeEnum,
    protobuf::{
        AlterCollationStmt, AlterDatabaseRefreshCollStmt, AlterDatabaseSetStmt, AlterDatabaseStmt,
        AlterDefaultPrivilegesStmt, AlterDomainStmt, AlterEnumStmt, AlterEventTrigStmt,
        AlterExtensionContentsStmt, AlterExtensionStmt, AlterFdwStmt, AlterForeignServerStmt,
        AlterFunctionStmt, AlterObjectDependsStmt, AlterObjectSchemaStmt, AlterOpFamilyStmt,
        AlterOperatorStmt, AlterOwnerStmt, AlterPolicyStmt, AlterPublicationStmt, AlterRoleSetStmt,
        AlterRoleStmt, AlterSeqStmt, AlterStatsStmt, AlterSubscriptionStmt, AlterSystemStmt,
        AlterTableMoveAllStmt, AlterTableSpaceOptionsStmt, AlterTableStmt,
        AlterTsConfigurationStmt, AlterTsDictionaryStmt, AlterTypeStmt, AlterUserMappingStmt,
        CallStmt, CheckPointStmt, ClosePortalStmt, ClusterStmt, CommentStmt, CompositeTypeStmt,
        ConstraintsSetStmt, CreateAmStmt, CreateCastStmt, CreateConversionStmt, CreateDomainStmt,
        CreateEnumStmt, CreateEventTrigStmt, CreateExtensionStmt, CreateFdwStmt,
        CreateForeignServerStmt, CreateForeignTableStmt, CreateFunctionStmt, CreateOpClassStmt,
        CreateOpFamilyStmt, CreatePLangStmt, CreatePolicyStmt, CreatePublicationStmt,
        CreateRangeStmt, CreateRoleStmt, CreateSchemaStmt, CreateSeqStmt, CreateStatsStmt,
        CreateStmt, CreateSubscriptionStmt, CreateTableAsStmt, CreateTableSpaceStmt,
        CreateTransformStmt, CreateTrigStmt, CreateUserMappingStmt, CreatedbStmt, DeallocateStmt,
        DeclareCursorStmt, DefineStmt, DiscardStmt, DoStmt, DropOwnedStmt, DropRoleStmt, DropStmt,
        DropSubscriptionStmt, DropTableSpaceStmt, DropUserMappingStmt, DropdbStmt, ExecuteStmt,
        FetchStmt, GrantRoleStmt, GrantStmt, ImportForeignSchemaStmt, IndexStmt, ListenStmt,
        LoadStmt, LockStmt, NotifyStmt, ObjectType, PrepareStmt, RangeVar, ReassignOwnedStmt,
        RefreshMatViewStmt, ReindexStmt, RenameStmt, RuleStmt, SecLabelStmt, TransactionStmt,
        TruncateStmt, UnlistenStmt, VacuumStmt, VariableSetKind, VariableSetStmt, ViewStmt,
    },
};

use super::Walk;
use crate::classify::contents::{Contents, Kind, Name, plain, text};

/// One statement a client can send that is always high risk.
struct Utility<'a> {
    phrase: &'static str,
    relations: Vec<&'a RangeVar>,
    reason: Option<Trait>,
}

impl Utility<'_> {
    fn add_to(self, contents: &mut Contents) {
        contents.add_risk(Risk::High);
        contents.traits.extend(self.reason);
        for relation in &self.relations {
            contents.add_relation(Kind::Object, relation);
        }
        let names: Vec<_> = self
            .relations
            .iter()
            .map(|relation| plain(&relation.relname))
            .collect();
        contents.add_effect(
            format!("{} {}", self.phrase, names.join(", "))
                .trim_end()
                .to_owned(),
        );
    }
}

trait Relations {
    fn relations(&self) -> Vec<&RangeVar>;
}

impl Relations for Option<RangeVar> {
    fn relations(&self) -> Vec<&RangeVar> {
        self.iter().collect()
    }
}

impl Relations for Vec<Node> {
    fn relations(&self) -> Vec<&RangeVar> {
        self.iter().filter_map(relation).collect()
    }
}

fn relation(node: &Node) -> Option<&RangeVar> {
    match &node.node {
        Some(NodeEnum::RangeVar(relation)) => Some(relation),
        Some(NodeEnum::VacuumRelation(vacuumed)) => vacuumed.relation.as_ref(),
        _ => None,
    }
}

macro_rules! relations_of {
    ($statement:ident) => {
        vec![]
    };
    ($statement:ident $relations:ident) => {
        $statement.$relations.relations()
    };
}

macro_rules! utilities {
    ($reason:expr => $($type:ident $phrase:literal $($relations:ident)?;)*) => {
        $(impl Walk for $type {
            fn walk(&self, contents: &mut Contents) {
                let relations = relations_of!(self $($relations)?);
                Utility { phrase: $phrase, relations, reason: $reason }.add_to(contents);
            }
        })*
    };
}

utilities! {
    Some(Trait::ChangesSchema) =>
    AlterTableStmt "alter table" relation;
    CreateStmt "create table" relation;
    CreateForeignTableStmt "create foreign table";
    CreateSeqStmt "create sequence" sequence;
    AlterSeqStmt "alter sequence" sequence;
    IndexStmt "create index on" relation;
    CreateStatsStmt "create statistics on" relations;
    AlterStatsStmt "alter statistics";
    TruncateStmt "truncate" relations;
    CreateTrigStmt "create trigger on" relation;
    RuleStmt "create rule on" relation;
    CreatePolicyStmt "create policy on" table;
    AlterPolicyStmt "alter policy on" table;
    CompositeTypeStmt "create type";
    CreateEnumStmt "create type";
    CreateRangeStmt "create type";
    AlterEnumStmt "alter type";
    AlterTypeStmt "alter type";
    CreateDomainStmt "create domain";
    AlterDomainStmt "alter domain";
    AlterCollationStmt "alter collation";
    DefineStmt "define an aggregate, operator, type or collation";
    CreateFunctionStmt "create function";
    AlterFunctionStmt "alter function";
    AlterObjectDependsStmt "change dependencies" relation;
    RenameStmt "rename" relation;
    AlterObjectSchemaStmt "change schema" relation;
    AlterOwnerStmt "change owner" relation;
    AlterOperatorStmt "alter operator";
    AlterTableMoveAllStmt "move tables to another tablespace";
    GrantStmt "grant or revoke access" objects;
    GrantRoleStmt "grant or revoke roles";
    AlterDefaultPrivilegesStmt "alter default privileges";
    CreateRoleStmt "create role";
    AlterRoleStmt "alter role";
    AlterRoleSetStmt "alter role";
    DropRoleStmt "drop role";
    DropOwnedStmt "drop everything a role owns";
    ReassignOwnedStmt "give everything a role owns to another";
    CreateTableSpaceStmt "create tablespace";
    DropTableSpaceStmt "drop tablespace";
    AlterTableSpaceOptionsStmt "alter tablespace";
    CreateExtensionStmt "create extension";
    AlterExtensionStmt "alter extension";
    AlterExtensionContentsStmt "alter extension";
    CreateFdwStmt "create foreign data wrapper";
    AlterFdwStmt "alter foreign data wrapper";
    CreateForeignServerStmt "create foreign server";
    AlterForeignServerStmt "alter foreign server";
    CreateUserMappingStmt "create user mapping";
    AlterUserMappingStmt "alter user mapping";
    DropUserMappingStmt "drop user mapping";
    ImportForeignSchemaStmt "import foreign schema";
    CreateAmStmt "create access method";
    CreateEventTrigStmt "create event trigger";
    AlterEventTrigStmt "alter event trigger";
    CreatePLangStmt "create language";
    CreateOpClassStmt "create operator class";
    CreateOpFamilyStmt "create operator family";
    AlterOpFamilyStmt "alter operator family";
    CreateConversionStmt "create conversion";
    CreateCastStmt "create cast";
    CreateTransformStmt "create transform";
    AlterTsDictionaryStmt "alter text search dictionary";
    AlterTsConfigurationStmt "alter text search configuration";
    CreatePublicationStmt "create publication";
    AlterPublicationStmt "alter publication";
    CreateSubscriptionStmt "create subscription";
    AlterSubscriptionStmt "alter subscription";
    DropSubscriptionStmt "drop subscription";
    CreatedbStmt "create database";
    AlterDatabaseStmt "alter database";
    AlterDatabaseRefreshCollStmt "alter database";
    AlterDatabaseSetStmt "alter database";
    SecLabelStmt "change a security label";
}

utilities! {
    Some(Trait::HiddenEffects) =>
    DoStmt "run a code block";
    CallStmt "call procedure";
    ExecuteStmt "run a prepared statement";
    LoadStmt "load a library into the server";
    FetchStmt "read from a cursor";
}

utilities! {
    None =>
    AlterSystemStmt "alter the server's settings";
    ClusterStmt "cluster" relation;
    VacuumStmt "vacuum or analyze" rels;
    ReindexStmt "reindex" relation;
    RefreshMatViewStmt "refresh" relation;
    LockStmt "lock" relations;
    CheckPointStmt "write a checkpoint";
    DiscardStmt "discard session state";
    ConstraintsSetStmt "change when constraints are checked";
    ClosePortalStmt "close cursor";
    DeallocateStmt "forget prepared statement";
    NotifyStmt "send notification";
    ListenStmt "listen for notifications";
    UnlistenStmt "stop listening for notifications";
}

/// Statements that hold a query. What the query reads and calls is worth showing too.
macro_rules! with_query {
    ($($type:ident $phrase:literal $reason:expr;)*) => {
        $(impl Walk for $type {
            fn walk(&self, contents: &mut Contents) {
                Utility { phrase: $phrase, relations: vec![], reason: $reason }.add_to(contents);
                self.query.walk(contents);
            }
        })*
    };
}

with_query! {
    DeclareCursorStmt "open cursor" None;
    PrepareStmt "prepare a statement" None;
}

impl Walk for ViewStmt {
    fn walk(&self, contents: &mut Contents) {
        let relations = self.view.relations();
        Utility {
            phrase: "create view",
            relations,
            reason: Some(Trait::ChangesSchema),
        }
        .add_to(contents);
        self.query.walk(contents);
    }
}

impl Walk for CreateTableAsStmt {
    fn walk(&self, contents: &mut Contents) {
        self.into.walk(contents);
        self.query.walk(contents);
    }
}

impl Walk for DropStmt {
    fn walk(&self, contents: &mut Contents) {
        let is_relation = matches!(
            self.remove_type(),
            ObjectType::ObjectTable
                | ObjectType::ObjectView
                | ObjectType::ObjectMatview
                | ObjectType::ObjectIndex
                | ObjectType::ObjectSequence
                | ObjectType::ObjectForeignTable
        );
        let dropped: Vec<_> = self.objects.iter().map(name_parts).collect();
        for parts in &dropped {
            if is_relation {
                contents.add_qualified(Kind::Object, parts);
            } else if self.remove_type() == ObjectType::ObjectSchema {
                contents.add_qualified(Kind::Schema, parts);
            }
        }
        let names = dropped
            .iter()
            .filter_map(|parts| parts.last().and_then(text));
        contents.add_high(Trait::ChangesSchema);
        contents.add_effect(format!(
            "drop {} {}",
            words(self.remove_type()),
            names.map(plain).collect::<Vec<_>>().join(", ")
        ));
    }
}

fn name_parts(object: &Node) -> &[Node] {
    match &object.node {
        Some(NodeEnum::String(_)) => std::slice::from_ref(object),
        Some(NodeEnum::List(list)) => &list.items,
        Some(NodeEnum::ObjectWithArgs(function)) => &function.objname,
        Some(NodeEnum::TypeName(name)) => &name.names,
        _ => &[],
    }
}

/// `OBJECT_FOREIGN_TABLE` is `foreign table`.
fn words(object: ObjectType) -> String {
    let name = object.as_str_name().trim_start_matches("OBJECT_");
    name.to_lowercase()
        .replace('_', " ")
        .replace("matview", "materialized view")
}

impl Walk for DropdbStmt {
    fn walk(&self, contents: &mut Contents) {
        contents.add_high(Trait::ChangesSchema);
        contents.add_high(Trait::DropsDatabase);
        contents.add_name(Name {
            kind: Kind::Database,
            schema: None,
            name: self.dbname.clone(),
        });
        contents.add_effect(format!("drop database {}", plain(&self.dbname)));
    }
}

impl Walk for CreateSchemaStmt {
    fn walk(&self, contents: &mut Contents) {
        contents.add_high(Trait::ChangesSchema);
        // Without a name it is called after a role.
        if !self.schemaname.is_empty() {
            contents.add_name(Name {
                kind: Kind::Schema,
                schema: None,
                name: self.schemaname.clone(),
            });
        }
        contents.add_effect(format!("create schema {}", plain(&self.schemaname)));
        self.schema_elts.walk(contents);
    }
}

impl Walk for CommentStmt {
    fn walk(&self, contents: &mut Contents) {
        contents.add_high(Trait::ChangesSchema);
        contents.add_effect(format!("comment on {}", words(self.objtype())));
    }
}

impl Walk for TransactionStmt {
    fn walk(&self, contents: &mut Contents) {
        let kind = self.kind().as_str_name().trim_start_matches("TRANS_STMT_");
        contents.add_risk(Risk::High);
        contents.add_effect(kind.to_lowercase().replace('_', " "));
    }
}

impl Walk for VariableSetStmt {
    fn walk(&self, contents: &mut Contents) {
        contents.add_risk(Risk::High);
        contents.add_effect(match self.kind() {
            VariableSetKind::VarReset => format!("reset {}", plain(&self.name)),
            VariableSetKind::VarResetAll => "reset every setting".to_owned(),
            VariableSetKind::VarSetValue
            | VariableSetKind::VarSetDefault
            | VariableSetKind::VarSetCurrent
            | VariableSetKind::VarSetMulti
            | VariableSetKind::Undefined => format!("set {}", plain(&self.name)),
        });
    }
}
