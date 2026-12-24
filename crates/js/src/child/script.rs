use std::rc::Rc;

use rquickjs::{Context, Ctx, Object, Promise, Runtime, Value as JsValue, context::EvalOptions};

use super::{
    host_class::define_global,
    intrinsics::Intrinsics,
    isolation::{Isolated, isolate},
    report::{define_print, report_last_expression, report_variables},
    session::Session,
    statements::find_results,
    thrown::{SCRIPT_FILE, engine_error, script_error, thrown_error},
};
use crate::{
    limits::{MEMORY_LIMIT_BYTES, STACK_LIMIT_BYTES},
    wire::{Failure, SentGlobal},
};

pub(crate) struct Script {
    pub source: String,
    pub globals: Vec<SentGlobal>,
}

impl Script {
    /// Never returns: the memory goes with the program.
    pub fn run(self, session: Session) -> ! {
        let session = Rc::new(session);
        let context = new_context().unwrap_or_else(|failure| session.finish(Err(failure)));
        context.with(|ctx| {
            let isolated = install(&ctx, &session, self.globals);
            let outcome = isolated
                .map_err(|error| engine_error(&ctx, &error))
                .and_then(|isolated| evaluate(&ctx, &self.source, isolated));
            session.finish(outcome)
        })
    }
}

fn new_context() -> Result<Context, Failure> {
    let runtime = Runtime::new().map_err(|_allocation| Failure::EngineFailed)?;
    runtime.set_memory_limit(MEMORY_LIMIT_BYTES);
    runtime.set_max_stack_size(STACK_LIMIT_BYTES);
    runtime.set_host_promise_rejection_tracker(Some(Box::new(
        |ctx, promise, reason, is_handled| {
            match Intrinsics::of(&ctx) {
                Ok(intrinsics) if is_handled => intrinsics.rejections.remove(&promise),
                Ok(intrinsics) => intrinsics.rejections.add(promise, reason),
                // Nothing of the script's has run yet
                Err(_not_installed) => {}
            }
        },
    )));
    Context::full(&runtime).map_err(|_allocation| Failure::EngineFailed)
}

fn install(
    ctx: &Ctx<'_>,
    session: &Rc<Session>,
    globals: Vec<SentGlobal>,
) -> rquickjs::Result<Isolated> {
    Intrinsics::install(ctx, session)?;
    define_print(ctx)?;
    globals
        .into_iter()
        .try_for_each(|global| define_global(ctx, global))?;
    isolate(ctx)
}

fn evaluate(ctx: &Ctx<'_>, source: &str, _isolated: Isolated) -> Result<(), Failure> {
    let main = start(ctx, source).map_err(|error| script_error(ctx, &error, source))?;
    let ended = finish(ctx, &main, source);
    if ended == Err(Failure::OutOfMemory) {
        // Its variables hold whatever filled the memory
        return Err(Failure::OutOfMemory);
    }
    let results = find_results(source);
    let last = match (&results.last_expression, &ended) {
        (Some(last), Ok(Some(value))) => Some((&source[last.clone()], value)),
        (None, _) | (_, Ok(None) | Err(_)) => None,
    };
    let reported = report_variables(ctx, (source, &results.variables), last)
        .map_err(|error| script_error(ctx, &error, source));
    let last_value = ended?;
    reported?;
    match (results.last_expression, last_value) {
        (Some(last), Some(value)) => {
            let start = last.start;
            report_last_expression(ctx, last, &value)
                .map_err(|error| script_error(ctx, &error, source).or_at(start))
        }
        (None, _) | (_, None) => Ok(()),
    }
}

/// Runs the source exactly as it is, up to its first `await`.
fn start<'js>(ctx: &Ctx<'js>, source: &str) -> rquickjs::Result<Promise<'js>> {
    let mut options = EvalOptions::default();
    options.strict = false;
    options.promise = true;
    options.filename = Some(SCRIPT_FILE.to_owned());
    ctx.eval_with_options(source, options)
}

/// Runs the rest, and gives the value of the script's last statement.
fn finish<'js>(
    ctx: &Ctx<'js>,
    main: &Promise<'js>,
    source: &str,
) -> Result<Option<JsValue<'js>>, Failure> {
    let drained = ctx.drain_jobs();
    let intrinsics = Intrinsics::of(ctx).map_err(|error| engine_error(ctx, &error))?;
    // From here on, making an error must not run the script's code
    intrinsics
        .drop_stack_hook
        .call::<_, ()>(())
        .map_err(|error| engine_error(ctx, &error))?;
    if let Err(error) = drained {
        let thrown = error
            .into_value(ctx)
            .map_err(|error| engine_error(ctx, &error))?;
        return Err(thrown_error(ctx, &thrown, source));
    }
    let Some(result) = main.result::<JsValue>() else {
        return Err(Failure::NeverSettles);
    };
    let ended = result.map_err(|error| script_error(ctx, &error, source))?;
    if let Some(reason) = intrinsics.rejections.first() {
        return Err(thrown_error(ctx, &reason, source));
    }
    completion_value(ctx, &ended).map_err(|error| engine_error(ctx, &error))
}

/// QuickJS wraps the value of the last statement, so that a promise there is not waited for.
/// A script that changes `Object.prototype` can replace the wrapper, so it is not trusted.
fn completion_value<'js>(
    ctx: &Ctx<'js>,
    wrapper: &JsValue<'js>,
) -> rquickjs::Result<Option<JsValue<'js>>> {
    let Some(wrapper) = wrapper.as_object().filter(|object| !object.is_proxy()) else {
        return Ok(None);
    };
    let own_property = &Intrinsics::of(ctx)?.own_property;
    let property: Option<Object> = own_property.call((wrapper.clone(), "value"))?;
    let Some(property) = property else {
        return Ok(None);
    };
    // The property of a getter has no `value`, and must not inherit one
    property.set_prototype(None)?;
    property.get("value").map(Some)
}
