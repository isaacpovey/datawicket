use datawicket_core::value::Value;
use rquickjs::{
    Class, Ctx, Error, Function, Result, Value as JsValue, context::EvalOptions, function::Rest,
};

use crate::{
    host::{HostCall, Reply},
    host_class::{HostHandle, define_hidden},
    intrinsics::{Intrinsics, throw_stopped},
    limits::VALUE_DEPTH_LIMIT,
    read::{display_text, read_for_display},
    run::ScriptEvent,
    show::{cut_below, shorten},
    unfit::Unfit,
};

const LABEL_LIMIT_CHARS: usize = 40;

/// Leaves out a variable the script ended before setting.
pub(crate) fn report_variables(ctx: &Ctx<'_>, names: &[&str]) -> Result<()> {
    for name in names {
        let Some(value) = read_variable(ctx, name)? else {
            continue;
        };
        if !value.is_undefined() {
            emit_result(ctx, name, read_for_display(ctx, &value)?)?;
        }
    }
    Ok(())
}

fn read_variable<'js>(ctx: &Ctx<'js>, name: &str) -> Result<Option<JsValue<'js>>> {
    let mut options = EvalOptions::default();
    options.strict = false;
    match ctx.eval_with_options(name, options) {
        Ok(value) => Ok(Some(value)),
        Err(Error::Exception) => {
            let thrown = ctx.catch();
            if thrown.is_uncatchable_error() {
                Err(ctx.throw(thrown))
            } else {
                Ok(None)
            }
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn report_last_expression<'js>(
    ctx: &Ctx<'js>,
    text: &str,
    value: &JsValue<'js>,
) -> Result<()> {
    if value.is_undefined() {
        return Ok(());
    }
    let shown = match host_result(ctx, value)? {
        Some(value) => value,
        None => read_for_display(ctx, value)?,
    };
    emit_result(ctx, text, shown)
}

/// What a host object left at the end of a script stands for, such as the rows of a query.
fn host_result<'js>(ctx: &Ctx<'js>, value: &JsValue<'js>) -> Result<Option<Value>> {
    let Ok(handle) = Class::<HostHandle>::from_value(value) else {
        return Ok(None);
    };
    let handle = handle.borrow().clone();
    let Some(method) = handle.class().result else {
        return Ok(None);
    };
    let arguments = Vec::new();
    let reply = handle.call(ctx, HostCall { method, arguments })?;
    Ok(Some(match reply {
        Reply::Value(value) => cut_below(value, VALUE_DEPTH_LIMIT),
        Reply::Object(object) => Unfit::HostObject(object.class().name).into_shown(),
        Reply::Undefined => Unfit::Undefined.into_shown(),
    }))
}

fn emit_result(ctx: &Ctx<'_>, text: &str, value: Value) -> Result<()> {
    let label = label(text);
    emit(ctx, ScriptEvent::Result { label, value })
}

/// One line of source. Characters that cannot be seen are written as escapes, so that a
/// label cannot hide part of what ran.
fn label(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let visible: String = words
        .join(" ")
        .chars()
        .map(|c| match c {
            '"' | '\'' | '\\' => c.to_string(),
            _ => c.escape_debug().to_string(),
        })
        .collect();
    shorten(&visible, LABEL_LIMIT_CHARS)
}

pub(crate) fn define_print<'js>(ctx: &Ctx<'js>) -> Result<()> {
    for name in ["print", "printjson"] {
        let print = Function::new(ctx.clone(), |ctx: Ctx<'js>, values: Rest<JsValue<'js>>| {
            emit(&ctx, ScriptEvent::Print(display_text(&ctx, &values.0)?))
        })?;
        define_hidden(&ctx.globals(), name, print.with_name(name)?.into_value())?;
    }
    Ok(())
}

fn emit(ctx: &Ctx<'_>, event: ScriptEvent) -> Result<()> {
    let session = &Intrinsics::of(ctx)?.session;
    session
        .emit(event)
        .map_err(|stopped| throw_stopped(ctx, stopped))
}
