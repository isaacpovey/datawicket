use std::rc::Rc;

use rquickjs::{
    Context, Ctx, Promise, Runtime, Value as JsValue, context::EvalOptions, promise::PromiseState,
};
use uuid::Uuid;

use crate::{
    capture::{define_capture, define_print},
    error::ScriptError,
    host::Global,
    host_class::define_global,
    intrinsics::Intrinsics,
    lexing::{gap_after, opens_strict},
    limits::{MEMORY_LIMIT_BYTES, SOURCE_LIMIT_BYTES, STACK_LIMIT_BYTES},
    session::Session,
    source_map::{Insertion, Rewritten},
    statements::{Capture, Captured, capture_statements},
    thrown::{SCRIPT_FILE, engine_error, thrown_error},
};

pub(crate) struct Script {
    pub source: String,
    pub globals: Vec<Global>,
}

enum Failure {
    /// The rewritten script is not valid. Nothing ran.
    Unreadable,
    Script(ScriptError),
}

impl From<ScriptError> for Failure {
    fn from(error: ScriptError) -> Self {
        Self::Script(error)
    }
}

impl Script {
    pub fn run(self, session: &Rc<Session>) -> Result<(), ScriptError> {
        if self.source.len() > SOURCE_LIMIT_BYTES {
            return Err(ScriptError::SourceTooLong);
        }
        let runtime = new_runtime(session)?;
        let capture = format!("capture_{}", Uuid::now_v7().simple());
        let Some(captured) = capture_statements(&self.source, &capture, session) else {
            return Err(explain_unreadable(&runtime, &self.source, session));
        };
        let Captured { script, captures } = captured;
        let environment = Environment {
            session,
            globals: self.globals,
            capture,
            captures,
        };
        let result = new_context(&runtime)?.with(|ctx| {
            environment
                .install(&ctx)
                .map_err(|error| engine_error(&ctx, &error))?;
            evaluate(&ctx, &script)
        });
        result.map_err(|failure| match failure {
            Failure::Unreadable => explain_unreadable(&runtime, &self.source, session),
            Failure::Script(error) => error,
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

fn new_context(runtime: &Runtime) -> Result<Context, ScriptError> {
    Context::full(runtime).map_err(|_allocation| ScriptError::EngineFailed)
}

struct Environment<'a> {
    session: &'a Rc<Session>,
    globals: Vec<Global>,
    capture: String,
    captures: Vec<Capture>,
}

impl Environment<'_> {
    fn install(self, ctx: &Ctx<'_>) -> rquickjs::Result<()> {
        Intrinsics::install(ctx, self.session)?;
        define_print(ctx)?;
        for global in self.globals {
            define_global(ctx, global)?;
        }
        define_capture(ctx, &self.capture, self.captures)
    }
}

fn evaluate<'js>(ctx: &Ctx<'js>, script: &Rewritten<'_>) -> Result<(), Failure> {
    let failed = |thrown: &JsValue<'js>| Err(thrown_error(ctx, thrown, script).into());
    let main = match start(ctx, script) {
        Ok(main) => main,
        Err(thrown) if thrown.is_uncatchable_error() => return failed(&thrown),
        Err(_syntax_error) => return Err(Failure::Unreadable),
    };
    if let Err(error) = ctx.drain_jobs() {
        let thrown = error
            .into_value(ctx)
            .map_err(|error| engine_error(ctx, &error))?;
        return failed(&thrown);
    }
    match main.state() {
        PromiseState::Pending => Err(ScriptError::NeverSettles.into()),
        PromiseState::Rejected => match main.result::<JsValue>() {
            Some(Err(_)) => failed(&ctx.catch()),
            Some(Ok(_)) | None => Err(ScriptError::EngineFailed.into()),
        },
        PromiseState::Resolved => {
            let intrinsics = Intrinsics::of(ctx).map_err(|error| engine_error(ctx, &error))?;
            let unhandled = intrinsics.rejections.first();
            unhandled.map_or(Ok(()), |reason| failed(&reason))
        }
    }
}

/// Fails with what was thrown, which is a syntax error unless it is uncatchable.
fn start<'js>(ctx: &Ctx<'js>, script: &Rewritten<'_>) -> Result<Promise<'js>, JsValue<'js>> {
    let mut options = EvalOptions::default();
    options.strict = false;
    options.promise = true;
    options.filename = Some(SCRIPT_FILE.to_owned());
    ctx.eval_with_options(script.code.as_str(), options)
        .map_err(|_error| ctx.catch())
}

/// Finds the syntax error in the source as the user wrote it, without running any of it.
fn explain_unreadable(runtime: &Runtime, source: &str, session: &Rc<Session>) -> ScriptError {
    let prologue = if opens_strict(source) {
        "'use strict';"
    } else {
        ""
    };
    let stop_at_once = Insertion {
        at: gap_after(source, 0).end,
        text: format!("{prologue}throw 0;"),
    };
    let script = Rewritten::new(source, vec![stop_at_once]);
    let context = match new_context(runtime) {
        Ok(context) => context,
        Err(error) => return error,
    };
    context.with(|ctx| {
        if let Err(error) = Intrinsics::install(&ctx, session) {
            return engine_error(&ctx, &error);
        }
        match start(&ctx, &script) {
            Ok(_valid) => ScriptError::UnclearStatements,
            Err(thrown) => thrown_error(&ctx, &thrown, &script),
        }
    })
}
