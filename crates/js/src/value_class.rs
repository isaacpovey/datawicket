use std::rc::Rc;

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use datawicket_core::value::Value;
use rquickjs::{
    Class, Ctx, Exception, Function, JsLifetime, Object, Result, Value as JsValue,
    class::{JsClass, Readable, Trace, Tracer},
    function::{Constructor, Rest, This},
    object::Property,
};
use uuid::Uuid;

use crate::{
    intrinsics::{Intrinsics, throw_stopped},
    read::{Argument, value_size, with_arguments},
    session::Session,
    show::bare_text,
    write::LARGEST_SAFE_INTEGER,
};

/// A value JavaScript has no type for. The value is held in Rust, so replacing methods or
/// adding fields in the script changes neither what the host gets nor what is printed.
#[derive(JsLifetime)]
pub(crate) struct ValueObject {
    value: Value,
    session: Rc<Session>,
}

impl ValueObject {
    fn new(ctx: &Ctx<'_>, value: Value) -> Result<Self> {
        let session = Rc::clone(&Intrinsics::of(ctx)?.session);
        session
            .hold(value_size(&value))
            .map_err(|stopped| throw_stopped(ctx, stopped))?;
        Ok(Self { value, session })
    }

    pub fn value(&self) -> &Value {
        &self.value
    }
}

impl Drop for ValueObject {
    fn drop(&mut self) {
        self.session.release(value_size(&self.value));
    }
}

impl<'js> Trace<'js> for ValueObject {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

impl<'js> JsClass<'js> for ValueObject {
    const NAME: &'static str = "Value";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

#[derive(JsLifetime)]
pub(crate) struct ValuePrototypes<'js> {
    object_id: Object<'js>,
    number_long: Object<'js>,
    number_decimal: Object<'js>,
    uuid: Object<'js>,
    bin_data: Object<'js>,
    /// For values a script can hold and pass back, but not make.
    other: Object<'js>,
}

impl<'js> ValuePrototypes<'js> {
    pub fn define(ctx: &Ctx<'js>) -> Result<Self> {
        let other = shared_prototype(ctx)?;
        let class = |definition| define_class(ctx, &other, definition);
        Ok(Self {
            object_id: class(OBJECT_ID)?,
            number_long: class(NUMBER_LONG)?,
            number_decimal: class(NUMBER_DECIMAL)?,
            uuid: class(UUID)?,
            bin_data: class(BIN_DATA)?,
            other,
        })
    }

    pub fn wrap(&self, value: Value) -> Result<JsValue<'js>> {
        let prototype = match &value {
            Value::ObjectId(_) => &self.object_id,
            Value::Int64(_) => &self.number_long,
            Value::Decimal(_) => &self.number_decimal,
            Value::Uuid(_) => &self.uuid,
            Value::Bytes(_) => &self.bin_data,
            Value::Null
            | Value::Bool(_)
            | Value::Int32(_)
            | Value::Double(_)
            | Value::Text(_)
            | Value::Date(_)
            | Value::Time(_)
            | Value::Timestamp(_)
            | Value::TimestampTz(_)
            | Value::Json(_)
            | Value::Array(_)
            | Value::Document(_)
            | Value::Tagged { .. } => &self.other,
        };
        let object = ValueObject::new(prototype.ctx(), value)?;
        Class::instance_proto(object, prototype.clone()).map(Class::into_value)
    }
}

fn shared_prototype<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let to_text = Function::new(ctx.clone(), |this: This<Class<'js, ValueObject>>| {
        bare_text(this.0.borrow().value()).into_owned()
    })?;
    let equals = Function::new(
        ctx.clone(),
        |this: This<Class<'js, ValueObject>>, other: JsValue<'js>| {
            Class::<ValueObject>::from_value(&other)
                .is_ok_and(|other| other.borrow().value() == this.0.borrow().value())
        },
    )?;
    let prototype = Object::new(ctx.clone())?;
    for (name, method) in [
        ("toString", to_text.clone()),
        // Without this JSON.stringify writes an id as {}
        ("toJSON", to_text),
        ("equals", equals),
    ] {
        prototype.prop(name, Property::from(method).writable().configurable())?;
    }
    Ok(prototype)
}

#[derive(Clone, Copy)]
struct ClassDefinition {
    name: &'static str,
    expects: &'static str,
    parse: fn(&[Value]) -> Option<Value>,
}

const OBJECT_ID: ClassDefinition = ClassDefinition {
    name: "ObjectId",
    expects: "24 hexadecimal digits",
    parse: |arguments| match arguments {
        [Value::Text(text)] => parse_object_id(text),
        [id @ Value::ObjectId(_)] => Some(id.clone()),
        _ => None,
    },
};

const NUMBER_LONG: ClassDefinition = ClassDefinition {
    name: "NumberLong",
    expects: "a whole number that fits in 64 bits, in quotes if it is above 2^53",
    parse: |arguments| match arguments {
        [Value::Text(text)] => text.parse().ok().map(Value::Int64),
        [Value::Int32(number)] => Some(Value::Int64((*number).into())),
        // A larger number was already rounded before it got here
        [Value::Double(number)] => number
            .to_string()
            .parse()
            .ok()
            .filter(|integer: &i64| integer.unsigned_abs() <= LARGEST_SAFE_INTEGER)
            .map(Value::Int64),
        [long @ Value::Int64(_)] => Some(long.clone()),
        _ => None,
    },
};

const NUMBER_DECIMAL: ClassDefinition = ClassDefinition {
    name: "NumberDecimal",
    expects: "a decimal number",
    parse: |arguments| match arguments {
        [Value::Text(text)] if is_decimal(text) => Some(Value::Decimal(text.clone())),
        [number @ (Value::Int32(_) | Value::Int64(_) | Value::Double(_))] => {
            Some(Value::Decimal(bare_text(number).into_owned()))
        }
        [decimal @ Value::Decimal(_)] => Some(decimal.clone()),
        _ => None,
    },
};

const UUID: ClassDefinition = ClassDefinition {
    name: "UUID",
    expects: "32 hexadecimal digits",
    parse: |arguments| match arguments {
        [Value::Text(text)] => Uuid::try_parse(text).ok().map(Value::Uuid),
        [uuid @ Value::Uuid(_)] => Some(uuid.clone()),
        _ => None,
    },
};

/// [`Value::Bytes`] has no subtype, so any other subtype is refused and not dropped.
const BIN_DATA: ClassDefinition = ClassDefinition {
    name: "BinData",
    expects: "subtype 0 and base64 text",
    parse: |arguments| match arguments {
        [Value::Int32(0), Value::Text(text)] => BASE64.decode(text).ok().map(Value::Bytes),
        _ => None,
    },
};

fn define_class<'js>(
    ctx: &Ctx<'js>,
    parent: &Object<'js>,
    definition: ClassDefinition,
) -> Result<Object<'js>> {
    let ClassDefinition {
        name,
        expects,
        parse,
    } = definition;
    let make = move |ctx: Ctx<'js>, arguments: Rest<JsValue<'js>>| {
        let arguments = arguments.0.iter().map(|value| Argument { name, value });
        let value = with_arguments(&ctx, arguments, |arguments| Ok(parse(&arguments)))?;
        match value {
            Some(value) => Class::instance(ctx.clone(), ValueObject::new(&ctx, value)?),
            None => Err(Exception::throw_type(
                &ctx,
                &format!("{name} expects {expects}"),
            )),
        }
    };
    let prototype = Object::new_proto(ctx.clone(), Some(parent))?;
    let constructor = Constructor::new_prototype(ctx, prototype.clone(), make)?;
    constructor.set_name(name)?;
    ctx.globals()
        .prop(name, Property::from(constructor).writable().configurable())?;
    Ok(prototype)
}

fn parse_object_id(text: &str) -> Option<Value> {
    let is_hex = text.len() == 24 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    let digits = u128::from_str_radix(text, 16).ok().filter(|_| is_hex)?;
    let [_, _, _, _, id @ ..] = digits.to_be_bytes();
    Some(Value::ObjectId(id))
}

fn is_decimal(text: &str) -> bool {
    let unsigned = |text: &str| text.strip_prefix(['+', '-']).unwrap_or(text).to_owned();
    let are_digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let text = unsigned(text);
    if ["nan", "infinity"].contains(&text.to_ascii_lowercase().as_str()) {
        return true;
    }
    let (number, exponent) = text.split_once(['e', 'E']).unwrap_or((&text, "0"));
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    are_digits(&format!("{whole}{fraction}")) && are_digits(&unsigned(exponent))
}
