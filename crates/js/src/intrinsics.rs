use std::{cell::RefCell, rc::Rc};

use rquickjs::{
    Ctx, Error, Exception, Function, JsLifetime, Object, Result, function::Constructor,
    runtime::UserDataGuard,
};

use crate::{
    host_class::HostPrototype,
    rejections::Rejections,
    session::{Session, Stopped},
    value_class::ValuePrototypes,
};

/// The built-ins this crate relies on, taken before the script can replace them.
#[derive(JsLifetime)]
pub(crate) struct Intrinsics<'js> {
    pub session: Rc<Session>,
    pub plain_prototype: Object<'js>,
    pub own_property: Function<'js>,
    pub has_own: Function<'js>,
    pub date: Constructor<'js>,
    pub date_prototype: Object<'js>,
    pub date_time: Function<'js>,
    pub pattern_prototype: Object<'js>,
    pub pattern_source: Function<'js>,
    pub pattern_flags: Function<'js>,
    pub error_stack: Function<'js>,
    pub drop_stack_hook: Function<'js>,
    pub is_built_in: Function<'js>,
    pub fits_64_bits: Function<'js>,
    pub iterator_prototype: Object<'js>,
    pub iterator_map: Function<'js>,
    pub values: ValuePrototypes<'js>,
    pub hosts: RefCell<Vec<HostPrototype<'js>>>,
    pub rejections: Rejections<'js>,
}

/// `RegExp.prototype.flags` reads fields a script can replace, so each flag is asked for
/// from the built-in that holds it.
///
/// The one safe way to tell a `Map` or a `Date` from a plain object, whatever its prototype,
/// is to try a method that fails on anything else. Making the error would run the script's
/// own `Error.prepareStackTrace`, so that is off meanwhile. Generators, the iterators of
/// built-ins and the call sites of a stack have no method that is harmless to try.
const TAKE_BUILT_INS: &str = "(() => {
    const own = Object.getOwnPropertyDescriptor;
    const getter = (built, name) => own(built.prototype, name).get;
    const asIntN = BigInt.asIntN;
    const apply = Reflect.apply;
    const isView = ArrayBuffer.isView;
    const isRawJson = JSON.isRawJSON;
    const error = Error;
    const limit = own(Error, 'stackTraceLimit');
    const prepare = own(Error, 'prepareStackTrace');
    const withoutStacks = action => {
        const limitBefore = apply(limit.get, error, []);
        const prepareBefore = apply(prepare.get, error, []);
        apply(limit.set, error, [0]);
        apply(prepare.set, error, [undefined]);
        try { return action(); } finally {
            apply(limit.set, error, [limitBefore]);
            apply(prepare.set, error, [prepareBefore]);
        }
    };
    const orUndefined = method => object => withoutStacks(() => {
        try { return apply(method, object, []); } catch {}
    });
    const key = {};
    const tests = [
        Number.prototype.valueOf, String.prototype.valueOf, Boolean.prototype.valueOf,
        Symbol.prototype.valueOf, BigInt.prototype.valueOf,
        Date.prototype.getTime, getter(RegExp, 'source'),
        getter(Map, 'size'), getter(Set, 'size'),
        WeakMap.prototype.has, WeakSet.prototype.has, WeakRef.prototype.deref,
        FinalizationRegistry.prototype.unregister,
        getter(ArrayBuffer, 'byteLength'), getter(SharedArrayBuffer, 'byteLength'),
        getter(DisposableStack, 'disposed'), getter(AsyncDisposableStack, 'disposed'),
    ];
    const passes = (test, object) => {
        try { apply(test, object, [key]); return true; } catch { return false; }
    };
    const isBuiltIn = object => isView(object) || isRawJson(object) || withoutStacks(() => {
        for (let i = 0; i < tests.length; i++) if (passes(tests[i], object)) return true;
        return false;
    });
    const flags = Object.entries({
        hasIndices: 'd', global: 'g', ignoreCase: 'i', multiline: 'm',
        dotAll: 's', unicode: 'u', unicodeSets: 'v', sticky: 'y',
    }).map(([name, letter]) => ({ get: getter(RegExp, name), letter }));
    const patternFlags = pattern => {
        let letters = '';
        for (let i = 0; i < flags.length; i++) {
            if (apply(flags[i].get, pattern, [])) letters += flags[i].letter;
        }
        return letters;
    };
    return {
        plainPrototype: Object.prototype,
        ownProperty: own,
        hasOwn: Object.hasOwn,
        date: Date,
        datePrototype: Date.prototype,
        dateTime: orUndefined(Date.prototype.getTime),
        patternPrototype: RegExp.prototype,
        patternSource: orUndefined(getter(RegExp, 'source')),
        patternFlags,
        errorStack: getter(Error, 'stack'),
        dropStackHook: () => { apply(prepare.set, error, [undefined]); },
        isBuiltIn,
        fits64Bits: integer => asIntN(64, integer) === integer,
        iteratorPrototype: Iterator.prototype,
        iteratorMap: Iterator.prototype.map,
    };
})()";

impl<'js> Intrinsics<'js> {
    pub fn install(ctx: &Ctx<'js>, session: &Rc<Session>) -> Result<()> {
        let taken: Object = ctx.eval(TAKE_BUILT_INS)?;
        let intrinsics = Self {
            session: Rc::clone(session),
            plain_prototype: taken.get("plainPrototype")?,
            own_property: taken.get("ownProperty")?,
            has_own: taken.get("hasOwn")?,
            date: taken.get("date")?,
            date_prototype: taken.get("datePrototype")?,
            date_time: taken.get("dateTime")?,
            pattern_prototype: taken.get("patternPrototype")?,
            pattern_source: taken.get("patternSource")?,
            pattern_flags: taken.get("patternFlags")?,
            error_stack: taken.get("errorStack")?,
            drop_stack_hook: taken.get("dropStackHook")?,
            is_built_in: taken.get("isBuiltIn")?,
            fits_64_bits: taken.get("fits64Bits")?,
            iterator_prototype: taken.get("iteratorPrototype")?,
            iterator_map: taken.get("iteratorMap")?,
            values: ValuePrototypes::define(ctx)?,
            hosts: RefCell::default(),
            rejections: Rejections::default(),
        };
        ctx.store_userdata(intrinsics)
            .map_err(|_in_use| Error::Unknown)?;
        Ok(())
    }

    pub fn of<'a>(ctx: &'a Ctx<'js>) -> Result<UserDataGuard<'a, Self>> {
        ctx.userdata().ok_or(Error::Unknown)
    }
}

/// Ends the script. QuickJS does not let a script catch an internal error.
pub(crate) fn throw_stopped(ctx: &Ctx<'_>, Stopped: Stopped) -> Error {
    Exception::throw_internal(ctx, "the script was stopped")
}
