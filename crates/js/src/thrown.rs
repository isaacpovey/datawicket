use rquickjs::{Ctx, Error, Value as JsValue, function::This};

use crate::{
    error::ScriptError, intrinsics::Intrinsics, limits::MESSAGE_LIMIT_CHARS, position::Position,
    read::display_text, show::shorten,
};

pub(crate) const SCRIPT_FILE: &str = "script";

/// Turns what a script threw into an error that points at the user's source.
pub(crate) fn thrown_error<'js>(
    ctx: &Ctx<'js>,
    thrown: &JsValue<'js>,
    source: &str,
) -> ScriptError {
    if means_out_of_memory(thrown) {
        return ScriptError::OutOfMemory;
    }
    match display_text(ctx, std::slice::from_ref(thrown)) {
        Ok(message) => ScriptError::Thrown {
            message: shorten(&message, MESSAGE_LIMIT_CHARS),
            position: thrown_at(ctx, thrown, source),
        },
        Err(error) => engine_error(ctx, &error),
    }
}

/// For a failure while the script's code or a host call runs.
pub(crate) fn script_error(ctx: &Ctx<'_>, error: &Error, source: &str) -> ScriptError {
    if error.is_exception() {
        thrown_error(ctx, &ctx.catch(), source)
    } else {
        engine_error(ctx, error)
    }
}

/// For failures outside the script's own code.
pub(crate) fn engine_error(ctx: &Ctx<'_>, error: &Error) -> ScriptError {
    if matches!(error, Error::Allocation) || means_out_of_memory(&ctx.catch()) {
        ScriptError::OutOfMemory
    } else {
        ScriptError::EngineFailed
    }
}

/// The other error a script cannot catch is the session's stop, which the session reports.
/// QuickJS throws null when it has no memory left for an error. A script that throws null
/// itself is reported wrongly, which is the rarer case.
fn means_out_of_memory(thrown: &JsValue<'_>) -> bool {
    thrown.is_uncatchable_error() || thrown.is_null()
}

fn thrown_at<'js>(ctx: &Ctx<'js>, thrown: &JsValue<'js>, source: &str) -> Option<Position> {
    let error = thrown.as_object().filter(|object| object.is_error())?;
    let read_stack = Intrinsics::of(ctx).ok()?.error_stack.clone();
    let stack: String = read_stack.call((This(error.clone()),)).ok()?;
    // The place comes last on its line, after the function's name, which can hold anything
    let (_, place) = stack
        .lines()
        .find_map(|line| line.rsplit_once(&format!("{SCRIPT_FILE}:")))?;
    let mut numbers = place
        .split(|c: char| !c.is_ascii_digit())
        .map_while(|number| number.parse().ok());
    Position::from_quickjs(source, numbers.next()?, numbers.next()?)
}

#[cfg(test)]
mod tests {
    use rquickjs::{Context, Error, Runtime, Value};

    use super::{engine_error, script_error};
    use crate::error::ScriptError;

    /// How much memory is left when a script fills it up differs between machines, so no
    /// script gets here every time.
    #[test]
    fn no_memory_for_an_error_is_out_of_memory() {
        let context = Context::full(&Runtime::new().unwrap()).unwrap();
        context.with(|ctx| {
            let null = || Value::new_null(ctx.clone());
            let ended = engine_error(&ctx, &ctx.throw(null()));
            assert_eq!(ended, ScriptError::OutOfMemory);
            let ended = script_error(&ctx, &ctx.throw(null()), "");
            assert_eq!(ended, ScriptError::OutOfMemory);
            assert_eq!(
                engine_error(&ctx, &Error::Unknown),
                ScriptError::EngineFailed
            );
        });
    }
}
