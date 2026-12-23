use datawicket_core::value::Value;
use rquickjs::{Array, Ctx, Exception, IntoJs, Object, Result, Value as JsValue, object::Property};
use time::OffsetDateTime;

use crate::{
    host::Reply, host_class::HostHandle, intrinsics::Intrinsics, limits::VALUE_DEPTH_LIMIT,
};

const NANOSECONDS_PER_MILLISECOND: i128 = 1_000_000;
/// The largest a JavaScript number holds without rounding.
pub(crate) const LARGEST_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

pub(crate) fn write_reply<'js>(ctx: &Ctx<'js>, reply: Reply) -> Result<JsValue<'js>> {
    match reply {
        Reply::Value(value) => Writer {
            ctx,
            intrinsics: &*Intrinsics::of(ctx)?,
        }
        .write(value, 0),
        Reply::Object(object) => HostHandle::wrap(ctx, object),
        Reply::Undefined => Ok(JsValue::new_undefined(ctx.clone())),
    }
}

struct Writer<'a, 'js> {
    ctx: &'a Ctx<'js>,
    intrinsics: &'a Intrinsics<'js>,
}

impl<'js> Writer<'_, 'js> {
    fn write(&self, value: Value, depth: usize) -> Result<JsValue<'js>> {
        match value {
            Value::Null => Ok(JsValue::new_null(self.ctx.clone())),
            Value::Bool(flag) => flag.into_js(self.ctx),
            Value::Int32(number) => number.into_js(self.ctx),
            Value::Int64(number) if number.unsigned_abs() <= LARGEST_SAFE_INTEGER => {
                number.into_js(self.ctx)
            }
            Value::Double(number) => number.into_js(self.ctx),
            Value::Text(text) => text.into_js(self.ctx),
            Value::TimestampTz(timestamp) => self.date(timestamp),
            Value::Array(_) | Value::Document(_) if depth == VALUE_DEPTH_LIMIT => Err(
                Exception::throw_range(self.ctx, "the value is nested too deeply"),
            ),
            Value::Array(items) => self.array(items, depth + 1),
            Value::Document(fields) => self.document(fields, depth + 1),
            Value::Int64(_)
            | Value::Decimal(_)
            | Value::Bytes(_)
            | Value::Uuid(_)
            | Value::Date(_)
            | Value::Time(_)
            | Value::Timestamp(_)
            | Value::Json(_)
            | Value::ObjectId(_)
            | Value::Tagged { .. } => self.intrinsics.values.wrap(value),
        }
    }

    /// A `Date` holds whole milliseconds. Anything finer keeps its precision as a value object.
    fn date(&self, timestamp: OffsetDateTime) -> Result<JsValue<'js>> {
        let nanoseconds = timestamp.unix_timestamp_nanos();
        let milliseconds = i64::try_from(nanoseconds / NANOSECONDS_PER_MILLISECOND);
        match milliseconds {
            Ok(milliseconds) if nanoseconds % NANOSECONDS_PER_MILLISECOND == 0 => {
                self.intrinsics.date.construct((milliseconds,))
            }
            _ => self.intrinsics.values.wrap(Value::TimestampTz(timestamp)),
        }
    }

    fn array(&self, items: Vec<Value>, depth: usize) -> Result<JsValue<'js>> {
        let array = Array::new(self.ctx.clone())?;
        for (item, index) in items.into_iter().zip(0u32..) {
            define_field(&array, index, self.write(item, depth)?)?;
        }
        Ok(array.into_value())
    }

    fn document(&self, fields: Vec<(String, Value)>, depth: usize) -> Result<JsValue<'js>> {
        let object = Object::new(self.ctx.clone())?;
        for (key, field) in fields {
            define_field(&object, key.as_str(), self.write(field, depth)?)?;
        }
        Ok(object.into_value())
    }
}

/// Assigning would run setters, and a field named `__proto__` would replace the prototype.
fn define_field<'js>(
    object: &Object<'js>,
    key: impl rquickjs::IntoAtom<'js>,
    value: JsValue<'js>,
) -> Result<()> {
    let field = Property::from(value);
    object.prop(key, field.writable().configurable().enumerable())
}
