use pg_query::protobuf::{
    JsonAggConstructor, JsonArgument, JsonArrayAgg, JsonArrayConstructor,
    JsonArrayQueryConstructor, JsonBehavior, JsonExprOp, JsonFuncExpr, JsonIsPredicate,
    JsonKeyValue, JsonObjectAgg, JsonObjectConstructor, JsonOutput, JsonParseExpr, JsonScalarExpr,
    JsonSerializeExpr, JsonTable, JsonTableColumn, JsonTablePathSpec, JsonValueExpr,
};

use super::{Walk, walk_fields, walk_nodes};
use crate::classify::contents::Contents;

walk_nodes! {
    JsonOutput { type_name } without { returning }
    JsonArgument { val } without { name }
    JsonValueExpr { raw_expr, formatted_expr } without { format }
    JsonBehavior { expr } without { btype, coerce, location }
    JsonTablePathSpec { string } without { name, name_location, location }
    JsonTableColumn { type_name, pathspec, columns, on_empty, on_error }
        without { coltype, name, format, wrapper, quotes, location }
    JsonKeyValue { key, value } without {}
    JsonIsPredicate { expr } without { format, item_type, unique_keys, location }
    JsonAggConstructor { output, agg_filter, agg_order, over } without { location }
}

/// Before Postgres 16 to 18, depending on the name, these were ordinary functions that
/// anyone could make.
macro_rules! walk_functions {
    ($($name:literal = $type:ident { $($field:ident),* } without { $($rest:ident),* })*) => {
        $(impl Walk for $type {
            fn walk(&self, contents: &mut Contents) {
                contents.add_keyword_function($name);
                walk_fields!(self => $type { $($field),* } without { $($rest),* }, contents);
            }
        })*
    };
}

walk_functions! {
    "json" = JsonParseExpr { expr, output } without { unique_keys, location }
    "json_scalar" = JsonScalarExpr { expr, output } without { location }
    "json_serialize" = JsonSerializeExpr { expr, output } without { location }
    "json_object" = JsonObjectConstructor { exprs, output }
        without { absent_on_null, unique, location }
    "json_array" = JsonArrayConstructor { exprs, output } without { absent_on_null, location }
    "json_array" = JsonArrayQueryConstructor { query, output }
        without { format, absent_on_null, location }
    "json_objectagg" = JsonObjectAgg { constructor, arg } without { absent_on_null, unique }
    "json_arrayagg" = JsonArrayAgg { constructor, arg } without { absent_on_null }
    "json_table" = JsonTable { context_item, pathspec, passing, columns, on_error }
        without { alias, lateral, location }
}

impl Walk for JsonFuncExpr {
    fn walk(&self, contents: &mut Contents) {
        match self.op() {
            JsonExprOp::JsonExistsOp => contents.add_keyword_function("json_exists"),
            JsonExprOp::JsonQueryOp => contents.add_keyword_function("json_query"),
            JsonExprOp::JsonValueOp => contents.add_keyword_function("json_value"),
            JsonExprOp::JsonTableOp => contents.add_keyword_function("json_table"),
            JsonExprOp::Undefined => contents.add_unknown(),
        }
        walk_fields!(self => JsonFuncExpr {
            context_item, pathspec, passing, output, on_empty, on_error
        } without { op, column_name, wrapper, quotes, location }, contents);
    }
}
