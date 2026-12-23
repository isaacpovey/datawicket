use pg_query::{
    Node, NodeEnum,
    protobuf::{DeleteStmt, InsertStmt, MultiAssignRef, RangeVar, ResTarget, UpdateStmt},
};

/// How a statement can be shown before it runs.
pub(super) enum Shape {
    ChangedRows(ChangedRows),
    NewRows(NewRows),
    /// Only the planner can say something about it.
    Planned,
    Unknown,
}

/// An `update` or `delete` of one table, by a filter on that table.
pub(super) struct ChangedRows {
    pub target: RangeVar,
    pub filter: Option<Box<Node>>,
    /// Empty for a `delete`.
    pub assignments: Vec<Assignment>,
}

pub(super) struct Assignment {
    pub column: String,
    pub value: Cell,
}

/// `insert … values`
pub(super) struct NewRows {
    pub target: RangeVar,
    /// Empty when the statement does not name them.
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    /// With `on conflict`, some of them may not be inserted.
    pub may_conflict: bool,
}

pub(super) enum Cell {
    Expression(Node),
    /// Decided when the statement runs.
    Default,
    /// One column of a query that gives several.
    PartOf(Node),
}

impl Shape {
    pub(super) fn of(statement: &NodeEnum) -> Self {
        let shown = if let NodeEnum::UpdateStmt(update) = statement {
            updated(update).map(Self::ChangedRows)
        } else if let NodeEnum::DeleteStmt(delete) = statement {
            deleted(delete).map(Self::ChangedRows)
        } else if let NodeEnum::InsertStmt(insert) = statement {
            inserted(insert).map(Self::NewRows)
        } else {
            None
        };
        let can_be_planned = matches!(
            statement,
            NodeEnum::SelectStmt(_)
                | NodeEnum::InsertStmt(_)
                | NodeEnum::UpdateStmt(_)
                | NodeEnum::DeleteStmt(_)
                | NodeEnum::MergeStmt(_)
        );
        match shown {
            Some(shape) => shape,
            None if can_be_planned => Self::Planned,
            None => Self::Unknown,
        }
    }
}

fn updated(update: &UpdateStmt) -> Option<ChangedRows> {
    let is_alone = update.with_clause.is_none()
        && update.from_clause.is_empty()
        && !is_cursor(update.where_clause.as_deref());
    is_alone.then_some(())?;
    Some(ChangedRows {
        target: update.relation.clone()?,
        filter: update.where_clause.clone(),
        assignments: update
            .target_list
            .iter()
            .map(assignment)
            .collect::<Option<_>>()?,
    })
}

fn deleted(delete: &DeleteStmt) -> Option<ChangedRows> {
    let is_alone = delete.with_clause.is_none()
        && delete.using_clause.is_empty()
        && !is_cursor(delete.where_clause.as_deref());
    is_alone.then_some(())?;
    Some(ChangedRows {
        target: delete.relation.clone()?,
        filter: delete.where_clause.clone(),
        assignments: vec![],
    })
}

/// `where current of` only works in the tab with the cursor.
fn is_cursor(filter: Option<&Node>) -> bool {
    filter.is_some_and(|filter| matches!(filter.node, Some(NodeEnum::CurrentOfExpr(_))))
}

fn assignment(target: &Node) -> Option<Assignment> {
    let (column, value) = whole_column(target)?;
    Some(Assignment {
        column: column.to_owned(),
        value: cell(value?),
    })
}

/// `None` for a part of a column, such as `sizes[2]`.
fn whole_column(target: &Node) -> Option<(&str, Option<&Node>)> {
    let Some(NodeEnum::ResTarget(target)) = &target.node else {
        return None;
    };
    let ResTarget {
        name,
        indirection,
        val,
        location: _,
    } = target.as_ref();
    indirection
        .is_empty()
        .then_some((name.as_str(), val.as_deref()))
}

fn cell(value: &Node) -> Cell {
    match &value.node {
        Some(NodeEnum::SetToDefault(_)) => Cell::Default,
        Some(NodeEnum::MultiAssignRef(part)) => part_of_row(part),
        _ => Cell::Expression(value.clone()),
    }
}

/// `(status, total) = ('paid', 1)` has a value for each column. A query there has not.
fn part_of_row(part: &MultiAssignRef) -> Cell {
    let Some(source) = part.source.as_deref() else {
        return Cell::Default;
    };
    let value = match &source.node {
        Some(NodeEnum::RowExpr(row)) => usize::try_from(part.colno - 1)
            .ok()
            .and_then(|index| row.args.get(index)),
        _ => None,
    };
    value.map_or_else(|| Cell::PartOf(source.clone()), cell)
}

fn inserted(insert: &InsertStmt) -> Option<NewRows> {
    let Some(NodeEnum::SelectStmt(values)) = &insert.select_stmt.as_ref()?.node else {
        return None;
    };
    let only_values = insert.with_clause.is_none()
        && values.with_clause.is_none()
        && values.sort_clause.is_empty()
        && values.limit_count.is_none()
        && values.limit_offset.is_none()
        && !values.values_lists.is_empty();
    only_values.then_some(())?;
    Some(NewRows {
        target: insert.relation.clone()?,
        columns: insert
            .cols
            .iter()
            .map(|column| Some(whole_column(column)?.0.to_owned()))
            .collect::<Option<_>>()?,
        rows: values.values_lists.iter().map(row).collect::<Option<_>>()?,
        may_conflict: insert.on_conflict_clause.is_some(),
    })
}

fn row(values: &Node) -> Option<Vec<Cell>> {
    match &values.node {
        Some(NodeEnum::List(row)) => Some(row.items.iter().map(cell).collect()),
        _ => None,
    }
}
