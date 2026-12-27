use datawicket_core::operation::{Risk, Trait};
use pg_query::{
    Node, NodeEnum,
    protobuf::{
        CmdType, CommonTableExpr, CopyStmt, CteCycleClause, CteSearchClause, DeleteStmt,
        ExplainStmt, IndexElem, InferClause, InsertStmt, IntoClause, JoinExpr, LockingClause,
        MergeMatchKind, MergeStmt, MergeWhenClause, OnConflictAction, OnConflictClause,
        RangeFunction, RangeSubselect, RangeTableFunc, RangeTableFuncCol, RangeTableSample,
        RangeVar, RawStmt, ResTarget, ReturningClause, SelectStmt, SortBy, UpdateStmt,
        VariableShowStmt, WindowDef, WithClause, a_const::Val,
    },
};

use super::{Walk, walk_fields, walk_nodes};
use crate::classify::contents::{Action, Answer, Contents, Kind, LOCKS_ROWS, name_of, plain};

walk_nodes! {
    RawStmt { stmt } without { stmt_location, stmt_len }
    RangeSubselect { subquery } without { lateral, alias }
    RangeFunction { functions, coldeflist } without { lateral, ordinality, is_rowsfrom, alias }
    RangeTableFunc { docexpr, rowexpr, namespaces, columns } without { lateral, alias, location }
    RangeTableFuncCol { type_name, colexpr, coldefexpr }
        without { colname, for_ordinality, is_not_null, location }
    ResTarget { indirection, val } without { name, location }
    WindowDef { partition_clause, order_clause, start_offset, end_offset }
        without { name, refname, frame_options, location }
    CteSearchClause { search_col_list } without { search_breadth_first, search_seq_column, location }
    CteCycleClause { cycle_col_list, cycle_mark_value, cycle_mark_default }
        without {
            cycle_mark_column, cycle_path_column, location, cycle_mark_type, cycle_mark_typmod,
            cycle_mark_collation, cycle_mark_neop
        }
    CommonTableExpr { ctequery, search_clause, cycle_clause }
        without {
            ctename, aliascolnames, ctematerialized, location, cterecursive, cterefcount,
            ctecolnames, ctecoltypes, ctecoltypmods, ctecolcollations
        }
    InferClause { index_elems, where_clause } without { conname, location }
    IndexElem { expr, collation, opclass, opclassopts }
        without { name, indexcolname, ordering, nulls_ordering }
    OnConflictClause { infer, target_list, where_clause } without { action, location }
    ReturningClause { options, exprs } without {}
}

impl Walk for SelectStmt {
    fn walk(&self, contents: &mut Contents) {
        self.with_clause.within(contents, |contents| {
            walk_fields!(self => SelectStmt {
                distinct_clause, into_clause, target_list, from_clause, where_clause, group_clause,
                having_clause, window_clause, values_lists, sort_clause, limit_offset, limit_count,
                locking_clause, larg, rarg
            } without { group_distinct, limit_option, with_clause, op, all }, contents);
        });
    }
}

impl Walk for InsertStmt {
    fn walk(&self, contents: &mut Contents) {
        add_change(
            contents,
            Change {
                verb: Verb::OfItsActions,
                actions: inserting(self.on_conflict_clause.as_deref()),
                target: self.relation.as_ref(),
            },
        );
        self.with_clause.within(contents, |contents| {
            walk_fields!(self => InsertStmt {
                cols, select_stmt, on_conflict_clause, returning_clause
            } without { relation, with_clause, r#override }, contents);
        });
    }
}

impl Walk for UpdateStmt {
    fn walk(&self, contents: &mut Contents) {
        add_change(
            contents,
            Change {
                verb: Verb::OfItsActions,
                actions: vec![Action::Update],
                target: self.relation.as_ref(),
            },
        );
        self.with_clause.within(contents, |contents| {
            walk_filter(&self.where_clause, contents);
            walk_fields!(self => UpdateStmt {
                target_list, from_clause, returning_clause
            } without { relation, where_clause, with_clause }, contents);
        });
    }
}

impl Walk for DeleteStmt {
    fn walk(&self, contents: &mut Contents) {
        add_change(
            contents,
            Change {
                verb: Verb::OfItsActions,
                actions: vec![Action::Delete],
                target: self.relation.as_ref(),
            },
        );
        self.with_clause.within(contents, |contents| {
            walk_filter(&self.where_clause, contents);
            walk_fields!(self => DeleteStmt {
                using_clause, returning_clause
            } without { relation, where_clause, with_clause }, contents);
        });
    }
}

impl Walk for MergeStmt {
    fn walk(&self, contents: &mut Contents) {
        add_change(
            contents,
            Change {
                verb: Verb::OfItsActions,
                actions: self.merge_when_clauses.iter().filter_map(merging).collect(),
                target: self.relation.as_ref(),
            },
        );
        // It may do nothing with the rows it matches.
        if let Some(target) = &self.relation {
            contents.add_relation(Kind::Relation, target);
        }
        self.with_clause.within(contents, |contents| {
            walk_filter(&self.join_condition, contents);
            walk_fields!(self => MergeStmt {
                source_relation, merge_when_clauses, returning_clause
            } without { relation, join_condition, with_clause }, contents);
        });
    }
}

impl Walk for MergeWhenClause {
    fn walk(&self, contents: &mut Contents) {
        let changes_unmatched_rows = self.match_kind()
            == MergeMatchKind::MergeWhenNotMatchedBySource
            && self.command_type() != CmdType::CmdNothing;
        if changes_unmatched_rows {
            walk_filter(&self.condition, contents);
        } else {
            self.condition.walk(contents);
        }
        walk_fields!(self => MergeWhenClause { target_list, values } without {
            condition, match_kind, command_type, r#override
        }, contents);
    }
}

fn inserting(on_conflict: Option<&OnConflictClause>) -> Vec<Action> {
    match on_conflict.map(OnConflictClause::action) {
        Some(OnConflictAction::OnconflictUpdate) => vec![Action::Insert, Action::Update],
        Some(
            OnConflictAction::OnconflictNothing
            | OnConflictAction::OnconflictNone
            | OnConflictAction::Undefined,
        )
        | None => vec![Action::Insert],
    }
}

fn merging(clause: &Node) -> Option<Action> {
    let Some(NodeEnum::MergeWhenClause(clause)) = &clause.node else {
        return None;
    };
    match clause.command_type() {
        CmdType::CmdInsert => Some(Action::Insert),
        CmdType::CmdUpdate => Some(Action::Update),
        CmdType::CmdDelete => Some(Action::Delete),
        CmdType::CmdNothing
        | CmdType::CmdSelect
        | CmdType::CmdMerge
        | CmdType::CmdUtility
        | CmdType::CmdUnknown
        | CmdType::Undefined => None,
    }
}

enum Verb {
    Copy,
    /// A `merge` or an `insert` with `on conflict` does more than its first word says.
    OfItsActions,
}

struct Change<'a> {
    verb: Verb,
    actions: Vec<Action>,
    target: Option<&'a RangeVar>,
}

/// A `with` query never hides the target: the server looks that up in the catalog.
fn add_change(contents: &mut Contents, change: Change<'_>) {
    contents.add_risk(Risk::Change);
    let Some(target) = change.target else {
        return contents.add_unknown();
    };
    let verb = match change.verb {
        Verb::Copy => "copy into".to_owned(),
        Verb::OfItsActions => verb(&change.actions),
    };
    for action in change.actions {
        contents.add_relation(Kind::Target(action), target);
    }
    contents.add_effect(format!("{verb} {}", name_of(target)));
}

/// Such as "insert or update in".
fn verb(actions: &[Action]) -> String {
    let all = [
        (Action::Insert, "insert"),
        (Action::Update, "update"),
        (Action::Delete, "delete"),
    ];
    let done = all.iter().filter(|(action, _)| actions.contains(action));
    match done.map(|(_, verb)| *verb).collect::<Vec<_>>()[..] {
        [] => "merge into".to_owned(),
        ["insert"] => "insert into".to_owned(),
        ["delete"] => "delete from".to_owned(),
        [only] => only.to_owned(),
        ref several => format!("{} in", several.join(" or ")),
    }
}

/// Only a literal FALSE rules out every row without referring to a column.
fn walk_filter(filter: &Option<Box<Node>>, contents: &mut Contents) {
    let columns = contents.columns;
    filter.walk(contents);
    if let Some(NodeEnum::AConst(value)) = filter.as_ref().and_then(|node| node.node.as_ref())
        && matches!(value.val, Some(Val::Boolval(boolean)) if !boolean.boolval)
    {
        return;
    }
    if contents.columns == columns {
        contents.add_high(Trait::NoFilter);
    }
}

impl Walk for RangeVar {
    fn walk(&self, contents: &mut Contents) {
        let hidden = self.schemaname.is_empty() && contents.common_tables.contains(&self.relname);
        let kind = if hidden {
            Kind::Shadowed
        } else {
            Kind::Relation
        };
        contents.add_relation(kind, self);
    }
}

impl Walk for RangeTableSample {
    /// Only a superuser can add a sampling method.
    fn walk(&self, contents: &mut Contents) {
        contents.answer = Answer::MayDiffer;
        walk_fields!(self => RangeTableSample { relation, args, repeatable } without {
            method, location
        }, contents);
    }
}

impl Walk for IntoClause {
    fn walk(&self, contents: &mut Contents) {
        contents.add_high(Trait::ChangesSchema);
        match &self.rel {
            Some(table) => {
                contents.add_relation(Kind::Object, table);
                contents.add_effect(format!("create table {}", name_of(table)));
            }
            None => contents.add_unknown(),
        }
    }
}

impl Walk for LockingClause {
    fn walk(&self, contents: &mut Contents) {
        contents.add_risk(Risk::Change);
        contents.add_effect(LOCKS_ROWS.to_owned());
    }
}

impl Walk for JoinExpr {
    fn walk(&self, contents: &mut Contents) {
        if self.is_natural || !self.using_clause.is_empty() {
            contents.add_implied_operators(&["="]);
        }
        walk_fields!(self => JoinExpr { larg, rarg, quals } without {
            jointype, is_natural, using_clause, join_using_alias, alias, rtindex
        }, contents);
    }
}

impl Walk for SortBy {
    fn walk(&self, contents: &mut Contents) {
        if !self.use_op.is_empty() {
            contents.add_qualified(Kind::Operator, &self.use_op);
        }
        self.node.walk(contents);
    }
}

trait Scope {
    /// Walks the `with` queries, then `body` while their names can be used.
    fn within(&self, contents: &mut Contents, body: impl FnOnce(&mut Contents));
}

impl Scope for Option<WithClause> {
    fn within(&self, contents: &mut Contents, body: impl FnOnce(&mut Contents)) {
        let outside = contents.common_tables.len();
        self.walk(contents);
        body(contents);
        contents.common_tables.truncate(outside);
    }
}

impl Walk for WithClause {
    /// Without `recursive`, a query sees the ones before it and not itself.
    fn walk(&self, contents: &mut Contents) {
        let names = || self.ctes.iter().filter_map(common_table_name);
        if self.recursive {
            contents.common_tables.extend(names());
            self.ctes.walk(contents);
            return;
        }
        for query in &self.ctes {
            query.walk(contents);
            contents.common_tables.extend(common_table_name(query));
        }
    }
}

fn common_table_name(node: &Node) -> Option<String> {
    match &node.node {
        Some(NodeEnum::CommonTableExpr(query)) => Some(query.ctename.clone()),
        _ => None,
    }
}

impl Walk for CopyStmt {
    fn walk(&self, contents: &mut Contents) {
        if self.is_from {
            add_change(
                contents,
                Change {
                    verb: Verb::Copy,
                    actions: vec![Action::Insert],
                    target: self.relation.as_ref(),
                },
            );
        } else {
            self.relation.walk(contents);
        }
        if self.is_program {
            contents.add_high(Trait::HiddenEffects);
            contents.add_effect("run a program on the server".to_owned());
        } else if !self.filename.is_empty() {
            contents.add_risk(Risk::High);
            contents.add_effect("use a file on the server".to_owned());
        }
        walk_fields!(self => CopyStmt { query, where_clause, options } without {
            relation, attlist, is_from, is_program, filename
        }, contents);
    }
}

impl Walk for ExplainStmt {
    fn walk(&self, contents: &mut Contents) {
        self.options.walk(contents);
        self.query.walk(contents);
        if only_plans(self) {
            *contents = std::mem::replace(contents, Contents::new()).explained();
        }
    }
}

/// With `analyze` the statement runs. `analyze false` only plans, but is labelled as if it did.
/// Without `analyze`, some other statements still run a part, such as the parameters of an `execute`.
fn only_plans(explain: &ExplainStmt) -> bool {
    let analyzes = explain.options.iter().any(|option| {
        matches!(&option.node, Some(NodeEnum::DefElem(option)) if option.defname == "analyze")
    });
    let is_query = explain.query.as_ref().is_some_and(|query| {
        matches!(
            query.node,
            Some(
                NodeEnum::SelectStmt(_)
                    | NodeEnum::InsertStmt(_)
                    | NodeEnum::UpdateStmt(_)
                    | NodeEnum::DeleteStmt(_)
                    | NodeEnum::MergeStmt(_)
            )
        )
    });
    is_query && !analyzes
}

impl Walk for VariableShowStmt {
    fn walk(&self, contents: &mut Contents) {
        contents.add_effect(format!("show {}", plain(&self.name)));
    }
}
