use rquickjs::{Ctx, Error, Value as JsValue, function::This};

use super::{intrinsics::Intrinsics, read::display_text};
use crate::{position::Position, wire::Failure};

pub(crate) const SCRIPT_FILE: &str = "script";

/// Turns what a script threw into an error that points at the user's source.
pub(crate) fn thrown_error<'js>(ctx: &Ctx<'js>, thrown: &JsValue<'js>, source: &str) -> Failure {
    if means_out_of_memory(thrown) {
        return Failure::OutOfMemory;
    }
    match display_text(ctx, std::slice::from_ref(thrown)) {
        Ok(message) => Failure::Thrown {
            message,
            offset: thrown_at(ctx, thrown, source).map(|position| position.offset),
        },
        Err(error) => engine_error(ctx, &error),
    }
}

impl Failure {
    /// Points at `start` if it is an error of the script's with no place of its own.
    pub fn or_at(mut self, start: usize) -> Self {
        if let Self::Thrown { offset, .. } = &mut self {
            offset.get_or_insert(start);
        }
        self
    }
}

/// For a failure while the script's code or a host call runs.
pub(crate) fn script_error(ctx: &Ctx<'_>, error: &Error, source: &str) -> Failure {
    if error.is_exception() {
        thrown_error(ctx, &ctx.catch(), source)
    } else {
        engine_error(ctx, error)
    }
}

/// For failures outside the script's own code.
pub(crate) fn engine_error(ctx: &Ctx<'_>, error: &Error) -> Failure {
    if matches!(error, Error::Allocation) || means_out_of_memory(&ctx.catch()) {
        Failure::OutOfMemory
    } else {
        Failure::EngineFailed
    }
}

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
    use crate::wire::Failure;

    /// How much memory is left when a script fills it up differs between machines, so no
    /// script gets here every time.
    #[test]
    fn no_memory_for_an_error_is_out_of_memory() {
        let context = Context::full(&Runtime::new().unwrap()).unwrap();
        context.with(|ctx| {
            let null = || Value::new_null(ctx.clone());
            let ended = engine_error(&ctx, &ctx.throw(null()));
            assert_eq!(ended, Failure::OutOfMemory);
            let ended = script_error(&ctx, &ctx.throw(null()), "");
            assert_eq!(ended, Failure::OutOfMemory);
            assert_eq!(engine_error(&ctx, &Error::Unknown), Failure::EngineFailed);
        });
    }
}
