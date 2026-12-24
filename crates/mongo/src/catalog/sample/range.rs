use std::cmp::{Ordering, Reverse};

use datawicket_core::catalog::ValueRange;
use mongodb::bson::{DateTime, Decimal128, RawBsonRef};

use crate::value::to_value;

/// More digits than a decimal has, so that a double next to one is not rounded onto it.
const DOUBLE_DIGITS: usize = 40;

/// The smallest and the largest number or date, in the order that the server sorts by.
#[derive(Default)]
pub(super) struct Range(Option<(Measure, Measure)>);

#[derive(Clone, Copy)]
enum Measure {
    Number(Number),
    Date(DateTime),
}

#[derive(Clone, Copy)]
enum Number {
    Int32(i32),
    Int64(i64),
    Double(f64),
    Decimal(Decimal128),
}

impl Range {
    pub(super) fn add(&mut self, value: RawBsonRef<'_>) {
        if let Some(measure) = Measure::of(value) {
            self.widen(measure);
        }
    }

    pub(super) fn merge(&mut self, other: &Self) {
        if let Some((smallest, largest)) = other.0 {
            self.widen(smallest);
            self.widen(largest);
        }
    }

    fn widen(&mut self, measure: Measure) {
        let (smallest, largest) = self.0.unwrap_or((measure, measure));
        self.0 = Some(match () {
            () if measure.compare(smallest).is_lt() => (measure, largest),
            () if measure.compare(largest).is_gt() => (smallest, measure),
            () => (smallest, largest),
        });
    }

    pub(super) fn into_values(self) -> Option<ValueRange> {
        let (smallest, largest) = self.0?;
        Some(ValueRange {
            smallest: to_value(smallest.bson()).ok()?,
            largest: to_value(largest.bson()).ok()?,
        })
    }
}

impl Measure {
    fn of(value: RawBsonRef<'_>) -> Option<Self> {
        if let RawBsonRef::Decimal128(number) = value {
            return Some(Self::Number(Number::Decimal(number)));
        }
        let int32 = value.as_i32().map(Number::Int32);
        let int64 = value.as_i64().map(Number::Int64);
        let double = value.as_f64().map(Number::Double);
        let number = int32.or(int64).or(double).map(Self::Number);
        number.or_else(|| value.as_datetime().map(Self::Date))
    }

    fn bson(self) -> RawBsonRef<'static> {
        match self {
            Self::Number(Number::Int32(number)) => RawBsonRef::Int32(number),
            Self::Number(Number::Int64(number)) => RawBsonRef::Int64(number),
            Self::Number(Number::Double(number)) => RawBsonRef::Double(number),
            Self::Number(Number::Decimal(number)) => RawBsonRef::Decimal128(number),
            Self::Date(date) => RawBsonRef::DateTime(date),
        }
    }

    fn compare(self, other: Self) -> Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.compare(right),
            (Self::Date(left), Self::Date(right)) => left.cmp(&right),
            (Self::Number(_), Self::Date(_)) => Ordering::Less,
            (Self::Date(_), Self::Number(_)) => Ordering::Greater,
        }
    }
}

impl Number {
    /// By what they are worth, whatever their types. Not a number comes before all others.
    fn compare(self, other: Self) -> Ordering {
        let known = match (self, other) {
            (Self::Int32(left), Self::Int32(right)) => Some(left.cmp(&right)),
            (Self::Int64(left), Self::Int64(right)) => Some(left.cmp(&right)),
            (Self::Double(left), Self::Double(right)) => left.partial_cmp(&right),
            (Self::Int32(_) | Self::Int64(_) | Self::Double(_) | Self::Decimal(_), _) => None,
        };
        known.unwrap_or_else(|| Digits::of(self).cmp(&Digits::of(other)))
    }
}

/// A number of any type, without rounding.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Digits {
    NotANumber,
    Negative(Reverse<Size>),
    Zero,
    Positive(Size),
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Size {
    Finite {
        /// How many places the decimal point is behind the start of the digits.
        point: i64,
        digits: String,
    },
    Infinite,
}

impl Digits {
    fn of(number: Number) -> Self {
        let text = match number {
            Number::Int32(number) => number.to_string(),
            Number::Int64(number) => number.to_string(),
            Number::Double(number) => format!("{number:.DOUBLE_DIGITS$e}"),
            Number::Decimal(number) => number.to_string(),
        };
        let size = text.trim_start_matches('-');
        if size == "NaN" {
            return Self::NotANumber;
        }
        match (Size::of(size), text.starts_with('-')) {
            (None, _) => Self::Zero,
            (Some(size), true) => Self::Negative(Reverse(size)),
            (Some(size), false) => Self::Positive(size),
        }
    }
}

impl Size {
    /// Reads `120`, `1.2e2` and `1.2E+2`. `None` for zero.
    fn of(text: &str) -> Option<Self> {
        if text.starts_with(['i', 'I']) {
            return Some(Self::Infinite);
        }
        let (number, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        let all = [whole, fraction].concat();
        let digits = all.trim_start_matches('0');
        let zeros = i64::try_from(all.len() - digits.len()).ok()?;
        let places = i64::try_from(whole.len()).ok()?;
        (!digits.is_empty()).then_some(Self::Finite {
            point: places - zeros + exponent.parse::<i64>().ok()?,
            digits: digits.trim_end_matches('0').to_owned(),
        })
    }
}
