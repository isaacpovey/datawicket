mod expression;
mod json;
mod query;
mod utility;

use pg_query::{Node, NodeEnum};

use super::contents::Contents;

/// Adds everything a part of the tree would do to `contents`.
///
/// The parser refuses trees deeper than 100 levels, so this cannot run out of stack.
trait Walk {
    fn walk(&self, contents: &mut Contents);
}

impl Contents {
    pub(in crate::classify) fn of(statement: &NodeEnum) -> Self {
        let mut contents = Self::new();
        statement.walk(&mut contents);
        contents
    }
}

impl<T: Walk> Walk for Vec<T> {
    fn walk(&self, contents: &mut Contents) {
        for item in self {
            item.walk(contents);
        }
    }
}

impl<T: Walk> Walk for Option<T> {
    fn walk(&self, contents: &mut Contents) {
        if let Some(item) = self {
            item.walk(contents);
        }
    }
}

impl<T: Walk> Walk for Box<T> {
    fn walk(&self, contents: &mut Contents) {
        self.as_ref().walk(contents);
    }
}

impl Walk for Node {
    fn walk(&self, contents: &mut Contents) {
        self.node.walk(contents);
    }
}

/// Walks the fields of a node. Every field is named, so that one added by a new parser
/// does not compile until someone says whether it can hold anything.
macro_rules! walk_fields {
    ($node:expr => $type:ident { $($field:ident),* } without { $($rest:ident),* }, $contents:expr) => {
        let $type { $($field,)* $($rest: _,)* } = $node;
        $($crate::classify::walk::Walk::walk($field, $contents);)*
    };
}

/// For nodes that do nothing besides what is in their fields.
macro_rules! walk_nodes {
    ($($type:ident { $($field:ident),* } without { $($rest:ident),* })*) => {
        $(impl $crate::classify::walk::Walk for $type {
            fn walk(&self, contents: &mut $crate::classify::contents::Contents) {
                walk_fields!(self => $type { $($field),* } without { $($rest),* }, contents);
            }
        })*
    };
}

use {walk_fields, walk_nodes};

/// Names every kind of node, so a kind added by a new parser does not compile until
/// someone decides what it means.
macro_rules! sort_nodes {
    (
        walked { $($walked:ident)* }
        harmless { $($harmless:ident)* }
        unexpected { $($unexpected:ident)* }
    ) => {
        impl Walk for NodeEnum {
            fn walk(&self, contents: &mut Contents) {
                match self {
                    $(Self::$walked(node) => node.walk(contents),)*
                    $(Self::$harmless(_))|* => {}
                    $(Self::$unexpected(_))|* => contents.add_unknown(),
                }
            }
        }
    };
}

sort_nodes! {
    walked {
        SelectStmt InsertStmt UpdateStmt DeleteStmt MergeStmt CopyStmt ExplainStmt VariableShowStmt
        RawStmt RangeVar RangeSubselect RangeFunction RangeTableFunc RangeTableFuncCol
        RangeTableSample JoinExpr ResTarget SortBy WindowDef GroupingSet LockingClause WithClause
        CommonTableExpr CtesearchClause CtecycleClause IntoClause InferClause IndexElem
        OnConflictClause MergeWhenClause ReturningClause
        AExpr BoolExpr ColumnRef FuncCall AIndices AIndirection AArrayExpr MultiAssignRef TypeCast
        CollateClause SubLink CaseExpr CaseWhen RowExpr CoalesceExpr MinMaxExpr GroupingFunc
        NamedArgExpr NullTest BooleanTest XmlExpr XmlSerialize CurrentOfExpr MergeSupportFunc
        AConst SqlvalueFunction
        TypeName ColumnDef DefElem List
        JsonOutput JsonArgument JsonValueExpr JsonBehavior JsonFuncExpr JsonTablePathSpec JsonTable
        JsonTableColumn JsonKeyValue JsonParseExpr JsonScalarExpr JsonSerializeExpr
        JsonObjectConstructor JsonArrayConstructor JsonArrayQueryConstructor JsonAggConstructor
        JsonObjectAgg JsonArrayAgg JsonIsPredicate
        AlterTableStmt AlterTableMoveAllStmt AlterCollationStmt AlterDomainStmt GrantStmt
        GrantRoleStmt AlterDefaultPrivilegesStmt VariableSetStmt CreateStmt CreateSchemaStmt
        CreateTableSpaceStmt DropTableSpaceStmt AlterTableSpaceOptionsStmt CreateExtensionStmt
        AlterExtensionStmt AlterExtensionContentsStmt CreateFdwStmt AlterFdwStmt
        CreateForeignServerStmt AlterForeignServerStmt CreateForeignTableStmt CreateUserMappingStmt
        AlterUserMappingStmt DropUserMappingStmt ImportForeignSchemaStmt CreatePolicyStmt
        AlterPolicyStmt CreateAmStmt CreateTrigStmt CreateEventTrigStmt AlterEventTrigStmt
        CreatePlangStmt CreateRoleStmt AlterRoleStmt AlterRoleSetStmt DropRoleStmt CreateSeqStmt
        AlterSeqStmt DefineStmt CreateDomainStmt CreateOpClassStmt CreateOpFamilyStmt
        AlterOpFamilyStmt DropStmt TruncateStmt CommentStmt SecLabelStmt DeclareCursorStmt
        ClosePortalStmt FetchStmt IndexStmt CreateStatsStmt AlterStatsStmt CreateFunctionStmt
        AlterFunctionStmt DoStmt CallStmt RenameStmt AlterObjectDependsStmt AlterObjectSchemaStmt
        AlterOwnerStmt AlterOperatorStmt AlterTypeStmt RuleStmt NotifyStmt ListenStmt UnlistenStmt
        TransactionStmt CompositeTypeStmt CreateEnumStmt CreateRangeStmt AlterEnumStmt ViewStmt
        LoadStmt CreatedbStmt AlterDatabaseStmt AlterDatabaseRefreshCollStmt AlterDatabaseSetStmt
        DropdbStmt AlterSystemStmt ClusterStmt VacuumStmt CreateTableAsStmt RefreshMatViewStmt
        CheckPointStmt DiscardStmt LockStmt ConstraintsSetStmt ReindexStmt CreateConversionStmt
        CreateCastStmt CreateTransformStmt PrepareStmt ExecuteStmt DeallocateStmt DropOwnedStmt
        ReassignOwnedStmt AlterTsdictionaryStmt AlterTsconfigurationStmt CreatePublicationStmt
        AlterPublicationStmt CreateSubscriptionStmt AlterSubscriptionStmt DropSubscriptionStmt
    }
    harmless {
        Alias ParamRef AStar Integer Float Boolean String BitString SetToDefault ReturningOption
        JsonFormat JsonReturning
    }
    // Made by the server, or only found in statements that are not walked into.
    unexpected {
        TableFunc Var Param Aggref WindowFunc WindowFuncRunCondition SubscriptingRef
        FuncExpr OpExpr DistinctExpr NullIfExpr ScalarArrayOpExpr SubPlan AlternativeSubPlan
        FieldSelect FieldStore RelabelType CoerceViaIo ArrayCoerceExpr ConvertRowtypeExpr
        CollateExpr CaseTestExpr ArrayExpr RowCompareExpr JsonConstructorExpr JsonExpr
        JsonTablePath JsonTablePathScan JsonTableSiblingJoin MergeAction CoerceToDomain
        CoerceToDomainValue NextValueExpr InferenceElem ReturningExpr TargetEntry
        RangeTblRef FromExpr OnConflictExpr Query RoleSpec TableLikeClause PartitionElem
        PartitionSpec PartitionBoundSpec PartitionRangeDatum PartitionCmd RangeTblEntry
        RtepermissionInfo RangeTblFunction TableSampleClause WithCheckOption SortGroupClause
        WindowClause RowMarkClause TriggerTransition SetOperationStmt ReturnStmt
        PlassignStmt AlterTableCmd AtalterConstraint ReplicaIdentityStmt ObjectWithArgs
        AccessPriv Constraint CreateOpClassItem StatsElem FunctionParameter InlineCodeBlock
        CallContext VacuumRelation PublicationTable PublicationObjSpec IntList OidList
    }
}
