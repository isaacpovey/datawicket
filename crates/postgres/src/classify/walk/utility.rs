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
        DeclareCursorStmt, DefineStmt, DiscardStmt, DoStmt, DropBehavior, DropOwnedStmt,
        DropRoleStmt, DropStmt, DropSubscriptionStmt, DropTableSpaceStmt, DropUserMappingStmt,
        DropdbStmt, ExecuteStmt, FetchStmt, GrantRoleStmt, GrantStmt, ImportForeignSchemaStmt,
        IndexStmt, ListenStmt, LoadStmt, LockStmt, NotifyStmt, ObjectType, PrepareStmt, RangeVar,
        ReassignOwnedStmt, RefreshMatViewStmt, ReindexStmt, RenameStmt, RuleStmt, SecLabelStmt,
        TransactionStmt, TransactionStmtKind, TruncateStmt, UnlistenStmt, VacuumStmt,
        VariableSetKind, VariableSetStmt, ViewStmt,
    },
};

use super::Walk;
use crate::classify::contents::{Action, Contents, Kind, Name, NamesAfter, name_of, plain, text};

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
            .map(|relation| name_of(relation))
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
    ($reason:expr => $($type:ident $phrase:literal $($relations:ident)? $(, $behavior:ident)?;)*) => {
        $(impl Walk for $type {
            fn walk(&self, contents: &mut Contents) {
                let relations = relations_of!(self $($relations)?);
                Utility { phrase: $phrase, relations, reason: $reason }.add_to(contents);
                $(add_cascade(contents, self.$behavior());)?
            }
        })*
    };
}

utilities! {
    Some(Trait::ChangesSchema) =>
    CreateStmt "create table" relation;
    CreateForeignTableStmt "create foreign table";
    CreateSeqStmt "create sequence" sequence;
    AlterSeqStmt "alter sequence" sequence;
    IndexStmt "create index on" relation;
    CreateStatsStmt "create statistics on" relations;
    AlterStatsStmt "alter statistics";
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
    GrantStmt "grant or revoke access" objects, behavior;
    GrantRoleStmt "grant or revoke roles", behavior;
    AlterDefaultPrivilegesStmt "alter default privileges";
    CreateRoleStmt "create role";
    AlterRoleStmt "alter role";
    AlterRoleSetStmt "alter role";
    DropRoleStmt "drop role";
    DropOwnedStmt "drop everything a role owns", behavior;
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

impl Walk for DiscardStmt {
    fn walk(&self, contents: &mut Contents) {
        contents.add_risk(Risk::High);
        contents.add_effect("discard session state".to_owned());
        contents.names_after = Some(NamesAfter::MayDiffer);
    }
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

impl Walk for TruncateStmt {
    fn walk(&self, contents: &mut Contents) {
        let relations = self.relations.relations();
        for relation in &relations {
            contents.add_relation(Kind::Target(Action::Truncate), relation);
        }
        Utility {
            phrase: "truncate",
            relations,
            reason: Some(Trait::ChangesSchema),
        }
        .add_to(contents);
        add_cascade(contents, self.behavior());
        contents.names_after = Some(NamesAfter::TheSame);
    }
}

impl Walk for AlterTableStmt {
    fn walk(&self, contents: &mut Contents) {
        Utility {
            phrase: "alter table",
            relations: self.relation.relations(),
            reason: Some(Trait::ChangesSchema),
        }
        .add_to(contents);
        for command in &self.cmds {
            if let Some(NodeEnum::AlterTableCmd(command)) = &command.node {
                add_cascade(contents, command.behavior());
            }
        }
    }
}

/// It reaches things that the statement does not name.
fn add_cascade(contents: &mut Contents, behavior: DropBehavior) {
    if behavior == DropBehavior::DropCascade {
        contents.traits.insert(Trait::HiddenEffects);
    }
}

impl Walk for DropStmt {
    fn walk(&self, contents: &mut Contents) {
        let dropped: Vec<_> = self.objects.iter().map(name_parts).collect();
        for parts in &dropped {
            add_object(contents, (self.remove_type(), parts));
        }
        add_cascade(contents, self.behavior());
        let names = dropped.iter().map(|parts| {
            let parts = parts.iter().filter_map(text).map(plain);
            parts.collect::<Vec<_>>().join(".")
        });
        contents.add_high(Trait::ChangesSchema);
        contents.add_effect(format!(
            "drop {} {}",
            words(self.remove_type()),
            names.collect::<Vec<_>>().join(", ")
        ));
    }
}

/// Only what an [`ObjectRef`](datawicket_core::catalog::ObjectRef) can stand for. A part of a
/// table counts as the table.
fn add_object(contents: &mut Contents, (object, parts): (ObjectType, &[Node])) {
    if is_relation(object) {
        contents.add_qualified(Kind::Object, parts);
    } else if is_part_of_relation(object)
        && let [relation @ .., _] = parts
    {
        contents.add_qualified(Kind::Object, relation);
    } else if object == ObjectType::ObjectSchema {
        contents.add_qualified(Kind::Schema, parts);
    } else if object == ObjectType::ObjectDatabase {
        contents.add_qualified(Kind::Database, parts);
    }
}

fn is_relation(object: ObjectType) -> bool {
    matches!(
        object,
        ObjectType::ObjectTable
            | ObjectType::ObjectView
            | ObjectType::ObjectMatview
            | ObjectType::ObjectIndex
            | ObjectType::ObjectSequence
            | ObjectType::ObjectForeignTable
    )
}

fn is_part_of_relation(object: ObjectType) -> bool {
    matches!(
        object,
        ObjectType::ObjectColumn
            | ObjectType::ObjectTabconstraint
            | ObjectType::ObjectTrigger
            | ObjectType::ObjectRule
            | ObjectType::ObjectPolicy
    )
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
        if let Some(object) = &self.object {
            add_object(contents, (self.objtype(), name_parts(object)));
        }
        contents.add_effect(format!("comment on {}", words(self.objtype())));
    }
}

impl Walk for TransactionStmt {
    fn walk(&self, contents: &mut Contents) {
        let kind = self.kind().as_str_name().trim_start_matches("TRANS_STMT_");
        contents.add_risk(Risk::High);
        contents.add_effect(kind.to_lowercase().replace('_', " "));
        if matches!(
            self.kind(),
            TransactionStmtKind::TransStmtCommit
                | TransactionStmtKind::TransStmtRollback
                | TransactionStmtKind::TransStmtRollbackTo
                | TransactionStmtKind::TransStmtPrepare
        ) {
            contents.names_after = Some(NamesAfter::TheSameOutsideTransaction);
        }
    }
}

impl Walk for VariableSetStmt {
    fn walk(&self, contents: &mut Contents) {
        contents.add_risk(Risk::High);
        contents.sets_session |= !self.is_local;
        let leads_names = |it: &&str| it.eq_ignore_ascii_case(&self.name);
        let settings = ["search_path", "role", "session_authorization"];
        if self.kind() == VariableSetKind::VarResetAll || settings.iter().any(leads_names) {
            contents.names_after = Some(NamesAfter::MayDiffer);
        }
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
