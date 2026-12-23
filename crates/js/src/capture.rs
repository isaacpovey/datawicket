use datawicket_core::value::Value;
use rquickjs::{Class, Ctx, Function, Result, Value as JsValue, function::Rest};

use crate::{
    host::{HostCall, Reply},
    host_class::{HostHandle, call_host, define_hidden},
    intrinsics::{Intrinsics, throw_stopped},
    read::{display_text, read_for_display},
    run::ScriptEvent,
    statements::Capture,
    unfit::Unfit,
};

/// Defines the function that reports each top-level result. The script cannot find it:
/// `name` is random, and a top-level `const` is not a property of the global object.
pub(crate) fn define_capture<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    captures: Vec<Capture>,
) -> Result<()> {
    let report = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, index: usize, value: JsValue<'js>| {
            captures
                .get(index)
                .map_or(Ok(()), |capture| report(&ctx, capture, value))
        },
    )?;
    define_hidden(&ctx.globals(), name, report.into_value())?;
    ctx.eval(format!(
        "const {name} = globalThis.{name}; delete globalThis.{name};"
    ))
}

fn report<'js>(ctx: &Ctx<'js>, capture: &Capture, value: JsValue<'js>) -> Result<()> {
    let host_result = if capture.is_last_expression {
        host_result(ctx, &value)?
    } else {
        None
    };
    let values = match host_result {
        Some(value) => vec![value],
        None => read_for_display(ctx, &[value])?,
    };
    values.into_iter().try_for_each(|value| {
        let label = capture.label.clone();
        emit(ctx, ScriptEvent::Result { label, value })
    })
}

/// What a host object left at the end of a script stands for, such as the rows of a query.
fn host_result<'js>(ctx: &Ctx<'js>, value: &JsValue<'js>) -> Result<Option<Value>> {
    let Ok(handle) = Class::<HostHandle>::from_value(value) else {
        return Ok(None);
    };
    let object = handle.borrow().object();
    let Some(method) = object.class().result else {
        return Ok(None);
    };
    let arguments = Vec::new();
    let reply = call_host(ctx, &*object, HostCall { method, arguments })?;
    Ok(Some(match reply {
        Reply::Value(value) => value,
        Reply::Object(object) => Unfit::HostObject(object.class().name).into_shown(),
        Reply::Undefined => Unfit::Undefined.into_shown(),
    }))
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
