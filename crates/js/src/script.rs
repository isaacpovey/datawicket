use std::rc::Rc;

use rquickjs::{Context, Ctx, Object, Promise, Runtime, Value as JsValue, context::EvalOptions};

use crate::{
    error::ScriptError,
    host::Global,
    host_class::define_global,
    intrinsics::Intrinsics,
    limits::{MEMORY_LIMIT_BYTES, SOURCE_LIMIT_BYTES, STACK_LIMIT_BYTES},
    report::{define_print, report_last_expression, report_variables},
    session::Session,
    statements::find_results,
    thrown::{SCRIPT_FILE, engine_error, script_error, thrown_error},
};

pub(crate) struct Script {
    pub source: String,
    pub globals: Vec<Global>,
}

impl Script {
    pub fn run(self, session: &Rc<Session>) -> Result<(), ScriptError> {
        if self.source.len() > SOURCE_LIMIT_BYTES {
            return Err(ScriptError::SourceTooLong);
        }
        let runtime = new_runtime(session)?;
        let context = Context::full(&runtime).map_err(|_allocation| ScriptError::EngineFailed)?;
        context.with(|ctx| {
            install(&ctx, session, self.globals).map_err(|error| engine_error(&ctx, &error))?;
            evaluate(&ctx, &self.source, session)
        })
    }
}

fn new_runtime(session: &Rc<Session>) -> Result<Runtime, ScriptError> {
    let runtime = Runtime::new().map_err(|_allocation| ScriptError::EngineFailed)?;
    runtime.set_memory_limit(MEMORY_LIMIT_BYTES);
    runtime.set_max_stack_size(STACK_LIMIT_BYTES);
    let session = Rc::clone(session);
    runtime.set_interrupt_handler(Some(Box::new(move || session.check().is_err())));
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
    Ok(runtime)
}

fn install(ctx: &Ctx<'_>, session: &Rc<Session>, globals: Vec<Global>) -> rquickjs::Result<()> {
    Intrinsics::install(ctx, session)?;
    define_print(ctx)?;
    globals
        .into_iter()
        .try_for_each(|global| define_global(ctx, global))
}

fn evaluate(ctx: &Ctx<'_>, source: &str, session: &Session) -> Result<(), ScriptError> {
    let main = start(ctx, source).map_err(|error| script_error(ctx, &error, source))?;
    let ended = finish(ctx, &main, source);
    if ended == Err(ScriptError::OutOfMemory) {
        // Its variables hold whatever filled the memory
        return Err(ScriptError::OutOfMemory);
    }
    let results = find_results(source, session);
    let reported = report_variables(ctx, &results.variables)
        .map_err(|error| script_error(ctx, &error, source));
    let last_value = ended?;
    reported?;
    match (results.last_expression, last_value) {
        (Some(last), Some(value)) => report_last_expression(ctx, last.text, &value)
            .map_err(|error| script_error(ctx, &error, source).or_at(source, last.start)),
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
) -> Result<Option<JsValue<'js>>, ScriptError> {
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
        return Err(ScriptError::NeverSettles);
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
