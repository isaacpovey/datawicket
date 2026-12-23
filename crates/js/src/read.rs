use std::fmt::{self, Write};

use datawicket_core::value::Value;
use rquickjs::{
    Array, Atom, Ctx, Error, Object, String as JsString, Value as JsValue, object::Filter,
};
use time::OffsetDateTime;

use crate::{
    error::ScriptError,
    host_class::HostHandle,
    intrinsics::{Intrinsics, throw_stopped},
    limits::VALUE_DEPTH_LIMIT,
    show::Shown,
    unfit::{ReadError, Step, Unfit},
    value_class::ValueObject,
};

/// Mirrors what [`Reader::spend`] counts.
pub(crate) fn value_size(value: &Value) -> usize {
    let content = match value {
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::ObjectId(_) => 0,
        Value::Decimal(text) | Value::Text(text) | Value::Json(text) => text.len(),
        Value::Bytes(bytes) => bytes.len(),
        Value::Array(items) => items.iter().map(value_size).sum(),
        Value::Document(fields) => fields
            .iter()
            .map(|(key, field)| size_of::<String>() + key.len() + value_size(field))
            .sum(),
        Value::Tagged { type_name, text } => type_name.len() + text.len(),
    };
    size_of::<Value>() + content
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// For the host, so anything that is not plain data is refused.
    Argument,
    /// For the user, so anything that is not plain data is named, and no code of the
    /// script's runs.
    Display,
}

/// Copies values out of QuickJS. Each property is read once, and what was read is what is
/// checked, so a value cannot change in between. The only code of the script's that runs is
/// the getters of an argument.
struct Reader<'a, 'js> {
    ctx: &'a Ctx<'js>,
    intrinsics: &'a Intrinsics<'js>,
    purpose: Purpose,
    output_left: usize,
    ancestors: Vec<Object<'js>>,
}

pub(crate) struct Argument<'a, 'js> {
    pub name: &'a str,
    pub value: &'a JsValue<'js>,
}

/// Calls `call` with what the arguments hold.
pub(crate) fn with_arguments<'a, 'js: 'a, T>(
    ctx: &Ctx<'js>,
    arguments: impl Iterator<Item = Argument<'a, 'js>>,
    call: impl FnOnce(Vec<Value>) -> rquickjs::Result<T>,
) -> rquickjs::Result<T> {
    let intrinsics = Intrinsics::of(ctx)?;
    let mut reader = Reader::new(ctx, &intrinsics, Purpose::Argument);
    intrinsics.session.with_arguments(|| {
        let values: rquickjs::Result<_> = arguments
            .map(|argument| {
                reader
                    .read(argument.value)
                    .map_err(|error| error.throw(ctx, argument.name))
            })
            .collect();
        call(values?)
    })
}

/// Fails only when the script has to end.
pub(crate) fn read_for_display<'js>(
    ctx: &Ctx<'js>,
    value: &JsValue<'js>,
) -> rquickjs::Result<Value> {
    let intrinsics = Intrinsics::of(ctx)?;
    Reader::new(ctx, &intrinsics, Purpose::Display)
        .read(value)
        .map_err(|error| throw_undisplayed(ctx, error))
}

/// One line for the user. Text is only quoted when it is inside another value.
pub(crate) fn display_text<'js>(
    ctx: &Ctx<'js>,
    values: &[JsValue<'js>],
) -> rquickjs::Result<String> {
    let intrinsics = Intrinsics::of(ctx)?;
    let mut line = BoundedText {
        text: String::new(),
        limit: intrinsics.session.output_left(),
    };
    for (index, value) in values.iter().enumerate() {
        let separator = if index == 0 { "" } else { " " };
        let value = read_for_display(ctx, value)?;
        let written = if let Value::Text(text) = &value {
            write!(line, "{separator}{text}")
        } else {
            write!(line, "{separator}{}", Shown(&value))
        };
        written.map_err(|fmt::Error| throw_undisplayed(ctx, ReadError::TooLarge))?;
    }
    Ok(line.text)
}

fn throw_undisplayed(ctx: &Ctx<'_>, error: ReadError) -> Error {
    if !matches!(error, ReadError::TooLarge) {
        return error.throw(ctx, "value");
    }
    match Intrinsics::of(ctx) {
        Ok(intrinsics) => throw_stopped(ctx, intrinsics.session.stop(ScriptError::TooMuchOutput)),
        Err(error) => error,
    }
}

/// Refuses to grow past its limit, since escapes can make text many times longer.
struct BoundedText {
    text: String,
    limit: usize,
}

impl Write for BoundedText {
    fn write_str(&mut self, part: &str) -> fmt::Result {
        if self.text.len() + part.len() > self.limit {
            return Err(fmt::Error);
        }
        self.text.push_str(part);
        Ok(())
    }
}

/// Shows a host's value with the depth limit of the script's own values.
pub(crate) fn cut_below(value: Value, levels: usize) -> Value {
    match value {
        Value::Array(_) | Value::Document(_) if levels == 0 => Unfit::TooDeep.into_shown(),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| cut_below(item, levels - 1))
                .collect(),
        ),
        Value::Document(fields) => Value::Document(
            fields
                .into_iter()
                .map(|(key, field)| (key, cut_below(field, levels - 1)))
                .collect(),
        ),
        value @ (Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Decimal(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::Json(_)
        | Value::ObjectId(_)
        | Value::Tagged { .. }) => value,
    }
}

impl<'a, 'js> Reader<'a, 'js> {
    fn new(ctx: &'a Ctx<'js>, intrinsics: &'a Intrinsics<'js>, purpose: Purpose) -> Self {
        Self {
            ctx,
            intrinsics,
            purpose,
            output_left: intrinsics.session.output_left(),
            ancestors: Vec::new(),
        }
    }

    fn read(&mut self, value: &JsValue<'js>) -> Result<Value, ReadError> {
        self.intrinsics
            .session
            .check()
            .map_err(ReadError::Stopped)?;
        self.spend(size_of::<Value>())?;
        match (self.purpose, self.read_exact(value)) {
            (Purpose::Display, Err(ReadError::Unfit { reason, .. })) => self.shown(reason),
            (Purpose::Display | Purpose::Argument, result) => result,
        }
    }

    fn shown(&mut self, reason: Unfit) -> Result<Value, ReadError> {
        let shown = reason.into_shown();
        self.spend(value_size(&shown))?;
        Ok(shown)
    }

    fn spend(&mut self, bytes: usize) -> Result<(), ReadError> {
        match self.purpose {
            Purpose::Argument => self.intrinsics.session.take_arguments(bytes),
            Purpose::Display => self
                .output_left
                .checked_sub(bytes)
                .map(|left| self.output_left = left),
        }
        .ok_or(ReadError::TooLarge)
    }

    fn read_exact(&mut self, value: &JsValue<'js>) -> Result<Value, ReadError> {
        if value.is_undefined() {
            return Err(Unfit::Undefined.into());
        }
        if value.is_null() {
            return Ok(Value::Null);
        }
        if let Some(flag) = value.as_bool() {
            return Ok(Value::Bool(flag));
        }
        if let Some(number) = value.as_number() {
            return Ok(number_value(value, number));
        }
        if let Some(text) = value.as_string() {
            return self.text(text).map(Value::Text);
        }
        if let Some(integer) = value.as_big_int() {
            // The conversion drops the bits that do not fit
            if !self.intrinsics.fits_64_bits.call((integer.clone(),))? {
                return Err(Unfit::IntegerTooLarge.into());
            }
            return Ok(Value::Int64(integer.clone().to_i64()?));
        }
        match value.as_object() {
            Some(object) => self.object(object),
            None => Err(Unfit::Symbol.into()),
        }
    }

    fn text(&mut self, text: &JsString<'js>) -> Result<String, ReadError> {
        let text = text.to_string().map_err(|error| {
            if matches!(error, Error::Utf8(_)) {
                return Unfit::BrokenText.into();
            }
            ReadError::Script(error)
        })?;
        self.spend(text.len())?;
        Ok(text)
    }

    fn object(&mut self, object: &Object<'js>) -> Result<Value, ReadError> {
        if object.is_proxy() {
            return Err(Unfit::Proxy.into());
        }
        if let Some(value) = object.as_class::<ValueObject>() {
            self.refuse_fields_past(object, 0)?;
            let value = value.borrow().value().clone();
            self.spend(value_size(&value))?;
            return Ok(value);
        }
        if let Some(handle) = object.as_class::<HostHandle>() {
            return Err(Unfit::HostObject(handle.borrow().class().name).into());
        }
        if object.is_function() {
            return Err(Unfit::Function.into());
        }
        if object.is_promise() {
            return Err(Unfit::Promise.into());
        }
        if let Some(array) = object.as_array() {
            return self.nested(object, |reader| reader.array(array));
        }
        self.by_prototype(object)
    }

    fn by_prototype(&mut self, object: &Object<'js>) -> Result<Value, ReadError> {
        let prototype = object.get_prototype();
        let has_prototype = |known: &Object<'js>| prototype.as_ref() == Some(known);
        if prototype.is_none() || has_prototype(&self.intrinsics.plain_prototype) {
            // A script can give any object the prototype of a plain one
            if self.purpose == Purpose::Argument && self.is_built_in(object)? {
                return Err(Unfit::NotPlain.into());
            }
            return self.nested(object, |reader| reader.document(object));
        }
        if has_prototype(&self.intrinsics.date_prototype) {
            return self.date(object);
        }
        if has_prototype(&self.intrinsics.pattern_prototype) {
            return self.pattern(object);
        }
        match self.purpose {
            Purpose::Argument => Err(Unfit::NotPlain.into()),
            Purpose::Display if object.is_error() => self.error_text(object).map(Value::Text),
            Purpose::Display if object.is_empty() => Err(Unfit::NotPlain.into()),
            Purpose::Display => self.nested(object, |reader| reader.document(object)),
        }
    }

    fn is_built_in(&self, object: &Object<'js>) -> Result<bool, ReadError> {
        Ok(object.is_error() || self.intrinsics.is_built_in.call((object.clone(),))?)
    }

    /// Dropping a field quietly could turn a narrow filter into one that matches everything.
    fn refuse_fields_past(&self, object: &Object<'js>, expected: usize) -> Result<(), ReadError> {
        let all = Filter::new().string().symbol().private();
        if self.purpose == Purpose::Argument && object.own_keys::<Atom>(all).count() != expected {
            return Err(Unfit::LostField.into());
        }
        Ok(())
    }

    fn nested(
        &mut self,
        object: &Object<'js>,
        read: impl FnOnce(&mut Self) -> Result<Value, ReadError>,
    ) -> Result<Value, ReadError> {
        if self.ancestors.contains(object) {
            return Err(Unfit::Circular.into());
        }
        if self.ancestors.len() == VALUE_DEPTH_LIMIT {
            return Err(Unfit::TooDeep.into());
        }
        self.ancestors.push(object.clone());
        let value = read(self);
        self.ancestors.pop();
        value
    }

    fn array(&mut self, array: &Array<'js>) -> Result<Value, ReadError> {
        let items = (0..array.len())
            .map(|index| {
                let key = u32::try_from(index).map_err(|_huge| ReadError::TooLarge)?;
                self.property(array, Atom::from_u32(self.ctx.clone(), key)?)
                    .map_err(|error| error.inside(|| Step::Index(index)))
            })
            .collect::<Result<_, _>>()?;
        // Only now, so that a hole is reported as one. The one other field is `length`
        self.refuse_fields_past(array, array.len() + 1)?;
        Ok(Value::Array(items))
    }

    fn document(&mut self, object: &Object<'js>) -> Result<Value, ReadError> {
        let keys = object
            .own_keys(Filter::new().string().enum_only())
            .collect::<rquickjs::Result<Vec<Atom>>>()?;
        self.refuse_fields_past(object, keys.len())?;
        keys.into_iter()
            .map(|key| self.field(object, key))
            .collect::<Result<_, _>>()
            .map(Value::Document)
    }

    fn field(
        &mut self,
        object: &Object<'js>,
        key: Atom<'js>,
    ) -> Result<(String, Value), ReadError> {
        self.spend(size_of::<String>())?;
        let name = self.text(&key.to_js_string()?)?;
        match self.property(object, key) {
            Ok(value) => Ok((name, value)),
            Err(error) => Err(error.inside(|| Step::Key(name))),
        }
    }

    fn property(&mut self, owner: &Object<'js>, key: Atom<'js>) -> Result<Value, ReadError> {
        let value = match self.purpose {
            Purpose::Argument => owner.get(key)?,
            Purpose::Display => match self.own_value(owner, &key) {
                Err(ReadError::Unfit { reason, .. }) => return self.shown(reason),
                value => value?,
            },
        };
        self.read(&value)
    }

    /// Reads a property without running a getter. A missing one is `undefined`.
    fn own_value(&self, object: &Object<'js>, key: &Atom<'js>) -> Result<JsValue<'js>, ReadError> {
        let descriptor: Option<Object> = self
            .intrinsics
            .own_property
            .call((object.clone(), key.to_value()?))?;
        let Some(descriptor) = descriptor else {
            return Ok(JsValue::new_undefined(self.ctx.clone()));
        };
        // The script may have added fields to the prototype
        descriptor.set_prototype(None)?;
        if descriptor.contains_key("get")? {
            return Err(Unfit::Getter.into());
        }
        Ok(descriptor.get("value")?)
    }

    fn error_text(&mut self, error: &Object<'js>) -> Result<String, ReadError> {
        let name = self.inherited_text(error, "name")?;
        let message = self.inherited_text(error, "message")?;
        Ok(match (name, message) {
            (Some(name), Some(message)) if !message.is_empty() => format!("{name}: {message}"),
            (Some(text), _) | (None, Some(text)) => text,
            (None, None) => "Error".to_owned(),
        })
    }

    fn inherited_text(
        &mut self,
        object: &Object<'js>,
        key: &str,
    ) -> Result<Option<String>, ReadError> {
        let mut owner = Some(object.clone());
        for _ in 0..VALUE_DEPTH_LIMIT {
            let Some(object) = owner.filter(|object| !object.is_proxy()) else {
                return Ok(None);
            };
            match self.own_value(&object, &Atom::from_str(self.ctx.clone(), key)?) {
                Ok(value) if value.is_undefined() => owner = object.get_prototype(),
                Ok(value) => {
                    return value.as_string().map(|text| self.text(text)).transpose();
                }
                Err(ReadError::Unfit { .. }) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    fn date(&self, date: &Object<'js>) -> Result<Value, ReadError> {
        let time: Option<JsValue> = self.intrinsics.date_time.call((date.clone(),))?;
        let Some(milliseconds) = time else {
            return Err(Unfit::NotPlain.into());
        };
        self.refuse_fields_past(date, 0)?;
        if !milliseconds.as_number().is_some_and(f64::is_finite) {
            return Err(Unfit::InvalidDate.into());
        }
        let nanoseconds = i128::from(milliseconds.get::<i64>()?) * 1_000_000;
        OffsetDateTime::from_unix_timestamp_nanos(nanoseconds)
            .map(Value::TimestampTz)
            .map_err(|_out_of_range| Unfit::InvalidDate.into())
    }

    fn pattern(&mut self, pattern: &Object<'js>) -> Result<Value, ReadError> {
        let source: Option<String> = self.intrinsics.pattern_source.call((pattern.clone(),))?;
        let Some(source) = source else {
            return Err(Unfit::NotPlain.into());
        };
        // `lastIndex`
        self.refuse_fields_past(pattern, 1)?;
        let flags: String = self.intrinsics.pattern_flags.call((pattern.clone(),))?;
        self.spend(source.len())?;
        Ok(Value::Tagged {
            type_name: "RegExp".to_owned(),
            text: format!("/{source}/{flags}"),
        })
    }
}

fn number_value<'js>(value: &JsValue<'js>, number: f64) -> Value {
    let is_negative_zero = number == 0.0 && number.is_sign_negative();
    match value.get::<i32>() {
        Ok(integer) if f64::from(integer) == number && !is_negative_zero => Value::Int32(integer),
        _ => Value::Double(number),
    }
}
