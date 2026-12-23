use std::sync::Arc;

use datawicket_core::value::Value;
use rquickjs::{
    Atom, Class, Ctx, Exception, Function, JsLifetime, Object, Result, Value as JsValue,
    atom::PredefinedAtom,
    class::{ClassKind, JsCell, JsClass, Readable, Trace, Tracer},
    function::{Constructor, Rest, This},
    object::Property,
};

use crate::{
    host::{Global, HostCall, HostClass, HostObject, Method, Reply},
    intrinsics::{Intrinsics, throw_stopped},
    read::{Argument, read_arguments},
    session::{CallError, Stopped},
    write::write_reply,
};

/// A script's reference to a host object.
#[derive(JsLifetime)]
pub(crate) struct HostHandle(Arc<dyn HostObject>);

impl HostHandle {
    pub fn wrap<'js>(ctx: &Ctx<'js>, object: Arc<dyn HostObject>) -> Result<JsValue<'js>> {
        let prototype = host_prototype(ctx, object.class())?;
        Class::instance_proto(Self(object), prototype).map(Class::into_value)
    }

    pub fn class(&self) -> &'static HostClass {
        self.0.class()
    }

    pub fn object(&self) -> Arc<dyn HostObject> {
        Arc::clone(&self.0)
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
        let object = this.borrow().object();
        let class = object.class();
        let prototype = host_prototype(ctx, class)?;
        if prototype.contains_key(key.clone())? {
            return prototype.get(key);
        }
        match class.member {
            Some(method) if !key.to_value()?.is_symbol() => {
                let arguments = vec![Value::Text(key.to_string()?)];
                let reply = call_host(ctx, &*object, HostCall { method, arguments })?;
                write_reply(ctx, reply)
            }
            _ => Ok(JsValue::new_undefined(ctx.clone())),
        }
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
            let object = Arc::clone(&object);
            let function = move |ctx: Ctx<'js>, arguments: Rest<JsValue<'js>>| {
                let call = MethodCall {
                    object: &*object,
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
                let object = host_object(&ctx, &this.0, class)?;
                let call = MethodCall {
                    object: &*object,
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

fn host_object<'js>(
    ctx: &Ctx<'js>,
    this: &JsValue<'js>,
    class: &'static HostClass,
) -> Result<Arc<dyn HostObject>> {
    Class::<HostHandle>::from_value(this)
        .ok()
        .map(|handle| handle.borrow().object())
        .filter(|object| std::ptr::eq(object.class(), class))
        .ok_or_else(|| Exception::throw_type(ctx, &format!("this is not a {}", class.name)))
}

struct MethodCall<'a, 'js> {
    object: &'a dyn HostObject,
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
    let host_call = HostCall {
        method: call.method.name,
        arguments: read_arguments(ctx, arguments)?,
    };
    write_reply(ctx, call_host(ctx, call.object, host_call)?)
}

pub(crate) fn call_host(ctx: &Ctx<'_>, object: &dyn HostObject, call: HostCall) -> Result<Reply> {
    let session = &Intrinsics::of(ctx)?.session;
    session.call(object, call).map_err(|error| match error {
        CallError::Stopped => throw_stopped(ctx, Stopped),
        CallError::Thrown(message) => Exception::throw_message(ctx, &message),
    })
}

/// Asks the host for one more item. `None` once there are no more.
fn next_item<'js>(ctx: &Ctx<'js>, object: &dyn HostObject) -> Result<Option<JsValue<'js>>> {
    let Some(method) = object.class().next_item else {
        return Ok(None);
    };
    let arguments = Vec::new();
    match call_host(ctx, object, HostCall { method, arguments })? {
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
            let object = this.0.borrow().object();
            while let Some(item) = next_item(&ctx, &*object)? {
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
    let object = handle.borrow().object();
    let next = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
        let item = next_item(&ctx, &*object)?;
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
