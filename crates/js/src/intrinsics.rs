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
    pub date: Constructor<'js>,
    pub date_prototype: Object<'js>,
    pub date_time: Function<'js>,
    pub pattern_prototype: Object<'js>,
    pub pattern_source: Function<'js>,
    pub pattern_flags: Function<'js>,
    pub error_stack: Function<'js>,
    pub fits_64_bits: Function<'js>,
    pub iterator_prototype: Object<'js>,
    pub iterator_map: Function<'js>,
    pub values: ValuePrototypes<'js>,
    pub hosts: RefCell<Vec<HostPrototype<'js>>>,
    pub rejections: Rejections<'js>,
}

/// `RegExp.prototype.flags` reads fields a script can replace, so each flag is asked for
/// from the built-in that holds it.
const TAKE_BUILT_INS: &str = "(() => {
    const own = Object.getOwnPropertyDescriptor;
    const asIntN = BigInt.asIntN;
    const apply = Reflect.apply;
    const flags = Object.entries({
        hasIndices: 'd', global: 'g', ignoreCase: 'i', multiline: 'm',
        dotAll: 's', unicode: 'u', unicodeSets: 'v', sticky: 'y',
    }).map(([name, letter]) => ({ get: own(RegExp.prototype, name).get, letter }));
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
        date: Date,
        datePrototype: Date.prototype,
        dateTime: Date.prototype.getTime,
        patternPrototype: RegExp.prototype,
        patternSource: own(RegExp.prototype, 'source').get,
        patternFlags,
        errorStack: own(Error.prototype, 'stack').get,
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
            date: taken.get("date")?,
            date_prototype: taken.get("datePrototype")?,
            date_time: taken.get("dateTime")?,
            pattern_prototype: taken.get("patternPrototype")?,
            pattern_source: taken.get("patternSource")?,
            pattern_flags: taken.get("patternFlags")?,
            error_stack: taken.get("errorStack")?,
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
