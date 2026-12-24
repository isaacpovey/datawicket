use std::ops::Range;

use rquickjs::{
    Class, Ctx, Error, Exception, Function, Result, Value as JsValue, context::EvalOptions,
    function::Rest,
};

use super::{
    host_class::{HostHandle, define_hidden},
    intrinsics::Intrinsics,
    read::{display_text, read_for_display},
};

/// Leaves out a variable the script ended before setting, and one that the last expression names
/// and shows, because a large value would not fit twice.
pub(crate) fn report_variables<'js>(
    ctx: &Ctx<'js>,
    (source, names): (&str, &[Range<usize>]),
    last: Option<(&str, &JsValue<'js>)>,
) -> Result<()> {
    for name in names {
        let label = &source[name.clone()];
        let Some(value) = read_variable(ctx, label)? else {
            continue;
        };
        if !value.is_undefined() && last != Some((label, &value)) {
            show(ctx, name.clone(), &value)?;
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
    label: Range<usize>,
    value: &JsValue<'js>,
) -> Result<()> {
    if value.is_undefined() {
        return Ok(());
    }
    let object = Class::<HostHandle>::from_value(value)
        .ok()
        .map(|object| object.borrow().clone())
        .filter(|object| object.class().result.is_some());
    let Some(object) = object else {
        return show(ctx, label, value);
    };
    Intrinsics::of(ctx)?
        .session
        .show_object(label, object.handle())
        .map(drop)
        .map_err(|message| Exception::throw_message(ctx, &message))
}

fn show<'js>(ctx: &Ctx<'js>, label: Range<usize>, value: &JsValue<'js>) -> Result<()> {
    let value = read_for_display(ctx, value)?;
    Intrinsics::of(ctx)?.session.show(label, value);
    Ok(())
}

pub(crate) fn define_print<'js>(ctx: &Ctx<'js>) -> Result<()> {
    for name in ["print", "printjson"] {
        let print = Function::new(ctx.clone(), |ctx: Ctx<'js>, values: Rest<JsValue<'js>>| {
            let text = display_text(&ctx, &values.0)?;
            Intrinsics::of(&ctx)?.session.print(text);
            Ok::<_, Error>(())
        })?;
        define_hidden(&ctx.globals(), name, print.with_name(name)?.into_value())?;
    }
    Ok(())
}
