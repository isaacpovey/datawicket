use pg_query::{
    NodeEnum,
    protobuf::{
        AArrayExpr, AExpr, AExprKind, AIndices, AIndirection, BoolExpr, BooleanTest, CaseExpr,
        CaseWhen, CoalesceExpr, CollateClause, ColumnDef, ColumnRef, CurrentOfExpr, DefElem,
        FuncCall, GroupingFunc, GroupingSet, List, MergeSupportFunc, MinMaxExpr, MultiAssignRef,
        NamedArgExpr, NullTest, RowExpr, SubLink, SubLinkType, TypeCast, TypeName, XmlExpr,
        XmlSerialize,
    },
};

use super::{Walk, walk_fields, walk_nodes};
use crate::classify::contents::{Contents, Kind, Name, text};

walk_nodes! {
    BoolExpr { args } without { xpr, boolop, location }
    AIndices { lidx, uidx } without { is_slice }
    AArrayExpr { elements } without { location, list_start, list_end }
    MultiAssignRef { source } without { colno, ncolumns }
    TypeCast { arg, type_name } without { location }
    CollateClause { arg } without { collname, location }
    CaseWhen { expr, result } without { xpr, location }
    RowExpr { args } without { xpr, row_typeid, row_format, colnames, location }
    CoalesceExpr { args } without { xpr, coalescetype, coalescecollid, location }
    MinMaxExpr { args } without { xpr, minmaxtype, minmaxcollid, inputcollid, op, location }
    GroupingFunc { args } without { xpr, refs, agglevelsup, location }
    GroupingSet { content } without { kind, location }
    NamedArgExpr { arg } without { xpr, name, argnumber, location }
    NullTest { arg } without { xpr, nulltesttype, argisrow, location }
    BooleanTest { arg } without { xpr, booltesttype, location }
    XmlExpr { named_args, args }
        without { xpr, op, name, arg_names, xmloption, indent, r#type, typmod, location }
    XmlSerialize { expr, type_name } without { xmloption, indent, location }
    List { items } without {}
    DefElem { arg } without { defnamespace, defname, defaction, location, arg_location }
    ColumnDef { type_name, raw_default, cooked_default, coll_clause, constraints, fdwoptions }
        without {
            colname, compression, inhcount, is_local, is_not_null, is_from_type, storage,
            storage_name, identity, identity_sequence, generated, coll_oid, location
        }
}

impl Walk for AExpr {
    fn walk(&self, contents: &mut Contents) {
        let is_between = matches!(
            self.kind(),
            AExprKind::AexprBetween
                | AExprKind::AexprNotBetween
                | AExprKind::AexprBetweenSym
                | AExprKind::AexprNotBetweenSym
        );
        if is_between {
            contents.add_implied_operators(&["<", ">", "<=", ">="]);
        } else {
            contents.add_qualified(Kind::Operator, &self.name);
        }
        walk_fields!(self => AExpr { lexpr, rexpr } without {
            kind, name, rexpr_list_start, rexpr_list_end, location
        }, contents);
    }
}

impl Walk for SubLink {
    fn walk(&self, contents: &mut Contents) {
        if !self.oper_name.is_empty() {
            contents.add_qualified(Kind::Operator, &self.oper_name);
        } else if self.sub_link_type() == SubLinkType::AnySublink {
            contents.add_implied_operators(&["="]);
        }
        walk_fields!(self => SubLink { testexpr, subselect } without {
            xpr, sub_link_type, sub_link_id, oper_name, location
        }, contents);
    }
}

impl Walk for CaseExpr {
    fn walk(&self, contents: &mut Contents) {
        if self.arg.is_some() {
            contents.add_implied_operators(&["="]);
        }
        walk_fields!(self => CaseExpr { arg, args, defresult } without {
            xpr, casetype, casecollid, location
        }, contents);
    }
}

impl Walk for ColumnRef {
    fn walk(&self, contents: &mut Contents) {
        let is_star = matches!(
            self.fields.last().and_then(|field| field.node.as_ref()),
            Some(NodeEnum::AStar(_))
        );
        contents.columns += usize::from(!is_star);
        if let [_, .., last] = self.fields.as_slice()
            && let Some(field) = text(last)
        {
            add_field(contents, field);
        }
    }
}

impl Walk for AIndirection {
    fn walk(&self, contents: &mut Contents) {
        self.arg.walk(contents);
        for step in &self.indirection {
            match text(step) {
                Some(field) => add_field(contents, field),
                None => step.walk(contents),
            }
        }
    }
}

fn add_field(contents: &mut Contents, field: &str) {
    contents.add_name(Name {
        kind: Kind::Field,
        schema: None,
        name: field.to_owned(),
    });
}

impl Walk for CurrentOfExpr {
    fn walk(&self, contents: &mut Contents) {
        // It picks one row, as a filter on a column does.
        contents.columns += 1;
    }
}

impl Walk for FuncCall {
    fn walk(&self, contents: &mut Contents) {
        contents.add_qualified(Kind::Function, &self.funcname);
        // The parser adds `pg_catalog` to this one itself.
        if self.funcname.last().and_then(text) == Some("json_object") {
            contents.add_keyword_function("json_object");
        }
        walk_fields!(self => FuncCall { args, agg_order, agg_filter, over } without {
            funcname, agg_within_group, agg_star, agg_distinct, func_variadic, funcformat, location
        }, contents);
    }
}

impl Walk for MergeSupportFunc {
    fn walk(&self, contents: &mut Contents) {
        contents.add_keyword_function("merge_action");
    }
}

impl Walk for TypeName {
    fn walk(&self, contents: &mut Contents) {
        contents.add_qualified(Kind::Type, &self.names);
        walk_fields!(self => TypeName { typmods, array_bounds } without {
            names, type_oid, setof, pct_type, typemod, location
        }, contents);
    }
}
