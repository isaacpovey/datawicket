use std::{rc::Rc, sync::Arc};

use rquickjs::{
    Atom, Class, Ctx, Exception, Function, JsLifetime, Object, Result, Value as JsValue,
    atom::PredefinedAtom,
    class::{ClassKind, JsCell, JsClass, Readable, Trace, Tracer},
    function::{Constructor, Rest, This},
    object::Property,
};

use crate::{
    host::{Global, HostCall, HostClass, HostObject, Method, Reply},
    host_objects::Held,
    intrinsics::{Intrinsics, throw_stopped},
    read::{Argument, with_arguments},
    session::{CallError, Stopped},
    write::write_reply,
};

/// A script's reference to a host object.
#[derive(Clone, JsLifetime)]
pub(crate) struct HostHandle(Rc<Held>);

impl HostHandle {
    fn new(ctx: &Ctx<'_>, object: Arc<dyn HostObject>) -> Result<Self> {
        let session = &Intrinsics::of(ctx)?.session;
        Held::new(session.objects(), object)
            .map(|held| Self(Rc::new(held)))
            .map_err(|stopped| throw_stopped(ctx, stopped))
    }

    pub fn wrap<'js>(ctx: &Ctx<'js>, object: Arc<dyn HostObject>) -> Result<JsValue<'js>> {
        let handle = Self::new(ctx, object)?;
        let prototype = host_prototype(ctx, handle.class())?;
        Class::instance_proto(handle, prototype).map(Class::into_value)
    }

    pub fn class(&self) -> &'static HostClass {
        self.0.class()
    }

    pub fn call(&self, ctx: &Ctx<'_>, call: HostCall) -> Result<Reply> {
        let session = &Intrinsics::of(ctx)?.session;
        let reply = match self.0.object() {
            Ok(object) => session.call(&*object, call),
            Err(stopped) => Err(stopped.into()),
        };
        reply.map_err(|error| match error {
            CallError::Stopped => throw_stopped(ctx, Stopped),
            CallError::Thrown(message) => Exception::throw_message(ctx, &message),
        })
    }
}

impl<'js> Trace<'js> for HostHandle {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

impl<'js> JsClass<'js> for HostHandle {
    const NAME: &'static str = "HostObject";
    const KIND: ClassKind = ClassKind::Exotic;
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }

    fn exotic_get_property(
        this: &JsCell<'js, Self>,
        ctx: &Ctx<'js>,
        key: Atom<'js>,
        _receiver: JsValue<'js>,
    ) -> Result<JsValue<'js>> {
        let handle = this.borrow().clone();
        let prototype = host_prototype(ctx, handle.class())?;
        if prototype.contains_key(key.clone())? {
            return prototype.get(key);
        }
        let nothing = Ok(JsValue::new_undefined(ctx.clone()));
        let Some(method) = handle.class().member else {
            return nothing;
        };
        if key.to_value()?.is_symbol() {
            return nothing;
        }
        // `await` asks any object for this
        if key == Atom::from_predefined(ctx.clone(), PredefinedAtom::Then) {
            return nothing;
        }
        let name = Argument {
            name: "the name",
            value: &key.to_js_string()?.into_value(),
        };
        let reply = with_arguments(ctx, std::iter::once(name), |arguments| {
            handle.call(ctx, HostCall { method, arguments })
        })?;
        write_reply(ctx, reply)
    }
}

#[derive(JsLifetime)]
pub(crate) struct HostPrototype<'js> {
    class: &'static HostClass,
    prototype: Object<'js>,
}

pub(crate) fn define_global<'js>(ctx: &Ctx<'js>, global: Global) -> Result<()> {
    match global {
        Global::Object { name, object } => {
            define_hidden(&ctx.globals(), name, HostHandle::wrap(ctx, object)?)
        }
        Global::Functions(object) => object.class().methods.iter().try_for_each(|method| {
            let handle = HostHandle::new(ctx, Arc::clone(&object))?;
            let function = move |ctx: Ctx<'js>, arguments: Rest<JsValue<'js>>| {
                let call = MethodCall {
                    handle: &handle,
                    method,
                    arguments: &arguments.0,
                };
                call_method(&ctx, &call)
            };
            let function = Function::new(ctx.clone(), function)?.with_name(method.name)?;
            // So that `new` works too
            function.set_constructor(true);
            define_hidden(&ctx.globals(), method.name, function.into_value())
        }),
    }
}

/// Like a built-in: scripts can replace it, but loops over fields skip it.
pub(crate) fn define_hidden<'js>(
    owner: &Object<'js>,
    name: &str,
    value: JsValue<'js>,
) -> Result<()> {
    owner.prop(name, Property::from(value).writable().configurable())
}

fn host_prototype<'js>(ctx: &Ctx<'js>, class: &'static HostClass) -> Result<Object<'js>> {
    let intrinsics = Intrinsics::of(ctx)?;
    let known = intrinsics
        .hosts
        .borrow()
        .iter()
        .find(|known| std::ptr::eq(known.class, class))
        .map(|known| known.prototype.clone());
    if let Some(prototype) = known {
        return Ok(prototype);
    }
    let prototype = Object::new(ctx.clone())?;
    if class.next_item.is_some() {
        define_iteration(ctx, &prototype)?;
    }
    for method in class.methods {
        let function =
            move |ctx: Ctx<'js>, this: This<JsValue<'js>>, arguments: Rest<JsValue<'js>>| {
                let handle = handle_of(&ctx, &this.0, class)?;
                let call = MethodCall {
                    handle: &handle,
                    method,
                    arguments: &arguments.0,
                };
                call_method(&ctx, &call)
            };
        let function = Function::new(ctx.clone(), function)?.with_name(method.name)?;
        define_hidden(&prototype, method.name, function.into_value())?;
    }
    intrinsics.hosts.borrow_mut().push(HostPrototype {
        class,
        prototype: prototype.clone(),
    });
    Ok(prototype)
}

fn handle_of<'js>(
    ctx: &Ctx<'js>,
    this: &JsValue<'js>,
    class: &'static HostClass,
) -> Result<HostHandle> {
    Class::<HostHandle>::from_value(this)
        .ok()
        .map(|handle| handle.borrow().clone())
        .filter(|handle| std::ptr::eq(handle.class(), class))
        .ok_or_else(|| Exception::throw_type(ctx, &format!("this is not a {}", class.name)))
}

struct MethodCall<'a, 'js> {
    handle: &'a HostHandle,
    method: &'static Method,
    arguments: &'a [JsValue<'js>],
}

fn call_method<'js>(ctx: &Ctx<'js>, call: &MethodCall<'_, 'js>) -> Result<JsValue<'js>> {
    let extra = std::iter::repeat("an extra argument");
    let names = call.method.parameters.iter().copied().chain(extra);
    let arguments = call
        .arguments
        .iter()
        .zip(names)
        .map(|(value, name)| Argument { name, value });
    let method = call.method.name;
    let reply = with_arguments(ctx, arguments, |arguments| {
        call.handle.call(ctx, HostCall { method, arguments })
    })?;
    write_reply(ctx, reply)
}

/// Asks the host for one more item. `None` once there are no more.
fn next_item<'js>(ctx: &Ctx<'js>, handle: &HostHandle) -> Result<Option<JsValue<'js>>> {
    let Some(method) = handle.class().next_item else {
        return Ok(None);
    };
    let arguments = Vec::new();
    match handle.call(ctx, HostCall { method, arguments })? {
        Reply::Undefined => Ok(None),
        item @ (Reply::Value(_) | Reply::Object(_)) => write_reply(ctx, item).map(Some),
    }
}

fn define_iteration<'js>(ctx: &Ctx<'js>, prototype: &Object<'js>) -> Result<()> {
    let iterate = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Class<'js, HostHandle>>| iterator(&ctx, &this.0),
    )?;
    let for_each = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Class<'js, HostHandle>>, visit: Function<'js>| {
            let handle = this.0.borrow().clone();
            while let Some(item) = next_item(&ctx, &handle)? {
                visit.call::<_, JsValue>((item,))?;
            }
            Ok::<_, rquickjs::Error>(())
        },
    )?;
    let map = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Class<'js, HostHandle>>, change: Function<'js>| {
            let items = iterator(&ctx, &this.0)?;
            let map = Intrinsics::of(&ctx)?.iterator_map.clone();
            map.call::<_, JsValue>((This(items), change))
        },
    )?;
    prototype.prop(
        PredefinedAtom::SymbolIterator,
        Property::from(iterate).writable().configurable(),
    )?;
    define_hidden(prototype, "forEach", for_each.into_value())?;
    define_hidden(prototype, "map", map.into_value())
}

fn iterator<'js>(ctx: &Ctx<'js>, handle: &Class<'js, HostHandle>) -> Result<Object<'js>> {
    let handle = handle.borrow().clone();
    let next = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
        let item = next_item(&ctx, &handle)?;
        let step = Object::new(ctx)?;
        step.prop("done", item.is_none())?;
        step.prop("value", item)?;
        Ok::<_, rquickjs::Error>(step)
    })?;
    let prototype = Intrinsics::of(ctx)?.iterator_prototype.clone();
    let iterator = Object::new_proto(ctx.clone(), Some(&prototype))?;
    define_hidden(&iterator, "next", next.into_value())?;
    Ok(iterator)
}
