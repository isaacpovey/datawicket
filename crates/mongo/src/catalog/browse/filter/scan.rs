use mongodb::bson::{Bson, Document};

use super::{
    FilterError, MAX_DEPTH, Problem,
    call::{Call, literal, regex},
};

/// In a script this sets what the object inherits from, not a field.
const PROTOTYPE: &str = "__proto__";
const INFINITY: &str = "Infinity";

pub(super) struct Scanner<'a> {
    typed: &'a str,
    at: usize,
    depth: usize,
}

type Scanned<T> = Result<T, FilterError>;

impl<'a> Scanner<'a> {
    pub(super) fn of(typed: &'a str) -> Self {
        Self {
            typed,
            at: 0,
            depth: 0,
        }
    }

    pub(super) fn only_document(mut self) -> Scanned<Document> {
        self.skip_blanks()?;
        if self.peek() != Some('{') {
            return self.fail(Problem::NotADocument);
        }
        let document = self.document()?;
        self.ends()?;
        Ok(document)
    }

    pub(super) fn only_value(mut self) -> Scanned<Bson> {
        let value = self.value()?;
        self.ends()?;
        Ok(value)
    }

    fn ends(&mut self) -> Scanned<()> {
        self.skip_blanks()?;
        match self.peek() {
            None => Ok(()),
            Some(_) => self.fail(Problem::Unexpected),
        }
    }

    /// The values between the brackets that this starts with, and what comes after those.
    pub(super) fn bracketed(mut self) -> Scanned<(Vec<Bson>, &'a str)> {
        let (open, end) = match self.peek() {
            Some('[') => ('[', ']'),
            _ => ('(', ')'),
        };
        self.enter(open)?;
        let values = self.values(end)?;
        Ok((values, self.rest()))
    }

    fn value(&mut self) -> Scanned<Bson> {
        self.skip_blanks()?;
        match self.peek() {
            Some('{') => self.document().map(Bson::Document),
            Some('[') => self.array(),
            Some('"' | '\'') => self.string().map(Bson::String),
            Some('/') => self.regex(),
            Some('+' | '-' | '.' | '0'..='9') => self.number(),
            Some(first) if starts_name(first) => self.word(),
            Some(_) | None => self.fail(Problem::Unexpected),
        }
    }

    fn document(&mut self) -> Scanned<Document> {
        self.enter('{')?;
        let mut document = Document::new();
        while !self.leaves('}')? {
            let start = self.at;
            let name = self.field_name()?;
            if name == PROTOTYPE {
                return fail_at(Problem::ForbiddenField, start);
            }
            if document.contains_key(&name) {
                return fail_at(Problem::RepeatedField, start);
            }
            self.skip_blanks()?;
            self.expect(':')?;
            document.insert(name, self.value()?);
            self.separate('}')?;
        }
        Ok(document)
    }

    fn array(&mut self) -> Scanned<Bson> {
        self.enter('[')?;
        self.values(']').map(Bson::Array)
    }

    /// Up to and with the character that ends them.
    fn values(&mut self, end: char) -> Scanned<Vec<Bson>> {
        let mut values = Vec::new();
        while !self.leaves(end)? {
            values.push(self.value()?);
            self.separate(end)?;
        }
        Ok(values)
    }

    fn field_name(&mut self) -> Scanned<String> {
        let start = self.at;
        let name = match self.peek() {
            Some('"' | '\'') => self.string()?,
            Some('0'..='9') => self.take_while(|next| next.is_ascii_digit()).to_owned(),
            Some(first) if starts_name(first) => self.take_while(continues_name).to_owned(),
            Some(_) | None => return self.fail(Problem::Unexpected),
        };
        match name.contains('\0') {
            true => fail_at(Problem::ForbiddenField, start),
            false => Ok(name),
        }
    }

    fn word(&mut self) -> Scanned<Bson> {
        let start = self.at;
        let word = self.take_while(continues_name);
        Ok(match word {
            "true" => Bson::Boolean(true),
            "false" => Bson::Boolean(false),
            "null" => Bson::Null,
            "NaN" => Bson::Double(f64::NAN),
            INFINITY => Bson::Double(f64::INFINITY),
            "new" => {
                self.skip_blanks()?;
                let name = self.take_while(continues_name);
                return self.call(Call { name, is_new: true }, start);
            }
            name => {
                let is_new = false;
                return self.call(Call { name, is_new }, start);
            }
        })
    }

    fn call(&mut self, call: Call<'_>, start: usize) -> Scanned<Bson> {
        self.skip_blanks()?;
        if self.peek() != Some('(') || !call.is_known() {
            return fail_at(Problem::NotALiteral, start);
        }
        self.enter('(')?;
        let arguments = self.values(')')?;
        match literal(call, &arguments) {
            Some(value) => Ok(value),
            None => fail_at(Problem::BadArgument, start),
        }
    }

    fn number(&mut self) -> Scanned<Bson> {
        let start = self.at;
        let sign = self.take_while(|next| next == '+' || next == '-');
        if sign.len() > 1 {
            return fail_at(Problem::Unexpected, start);
        }
        if self.rest().starts_with(INFINITY) {
            self.at += INFINITY.len();
            if self.peek().is_some_and(continues_name) {
                return self.fail(Problem::Unexpected);
            }
            let is_negative = sign == "-";
            return Ok(Bson::Double(match is_negative {
                true => f64::NEG_INFINITY,
                false => f64::INFINITY,
            }));
        }
        let digits = self.digits();
        let text = format!("{sign}{digits}");
        // A script reads 010 as 8
        let is_octal = digits.len() > 1
            && digits.starts_with('0')
            && digits.chars().all(|digit| digit.is_ascii_digit());
        match self.peek() {
            Some(next) if continues_name(next) => self.fail(Problem::Unexpected),
            _ if is_octal => fail_at(Problem::Unexpected, start),
            _ => number(&text).map_or_else(|| fail_at(Problem::Unexpected, start), Ok),
        }
    }

    fn digits(&mut self) -> &'a str {
        let start = self.at;
        let mut last = ' ';
        self.take_while(|next| {
            let is_exponent = matches!(last, 'e' | 'E') && matches!(next, '+' | '-');
            last = next;
            next.is_ascii_digit() || matches!(next, '.' | 'e' | 'E') || is_exponent
        });
        &self.typed[start..self.at]
    }

    fn regex(&mut self) -> Scanned<Bson> {
        let start = self.at;
        self.expect('/')?;
        let mut in_class = false;
        loop {
            match self.next() {
                Some('/') if !in_class => break,
                Some('[') => in_class = true,
                Some(']') => in_class = false,
                Some('\\') if self.peek().is_some_and(|next| !ends_line(next)) => {
                    self.next();
                }
                Some(next) if !ends_line(next) && next != '\\' => {}
                Some(_) | None => return fail_at(Problem::Unexpected, start),
            }
        }
        let pattern = &self.typed[start + 1..self.at - 1];
        let options = self.take_while(continues_name);
        regex(pattern, options).map_or_else(|| fail_at(Problem::Unexpected, start), Ok)
    }

    fn string(&mut self) -> Scanned<String> {
        let start = self.at;
        let quote = self.next();
        let mut text = String::new();
        loop {
            match self.next() {
                next if next == quote && next.is_some() => return Ok(text),
                Some('\\') if self.escaped(&mut text).is_some() => {}
                Some('\\' | '\n' | '\r') | None => return fail_at(Problem::Unexpected, start),
                Some(next) => text.push(next),
            }
        }
    }

    /// `None` for what a script would refuse or read in a way few people expect.
    fn escaped(&mut self, text: &mut String) -> Option<()> {
        text.push(match self.next()? {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'v' => '\u{b}',
            '0' if !self.peek()?.is_ascii_digit() => '\0',
            'x' => char::from_u32(self.code_unit(2)?.into())?,
            'u' => self.code_point()?,
            '0'..='9' | '\n' | '\r' => return None,
            plain => plain,
        });
        Some(())
    }

    /// After `\u`: four digits, twice for a character that takes two, or any number in braces.
    fn code_point(&mut self) -> Option<char> {
        if self.peek() == Some('{') {
            self.next();
            let digits = self.take_while(|next| next.is_ascii_hexdigit());
            let code = u32::from_str_radix(digits, 16).ok()?;
            return (self.next()? == '}').then(|| char::from_u32(code))?;
        }
        let first = self.code_unit(4)?;
        if let Some(whole) = char::from_u32(first.into()) {
            return Some(whole);
        }
        let is_next = self.next()? == '\\' && self.next()? == 'u';
        let second = is_next.then(|| self.code_unit(4))??;
        char::decode_utf16([first, second]).next()?.ok()
    }

    fn code_unit(&mut self, digits: usize) -> Option<u16> {
        let text = self.rest().get(..digits)?;
        self.at += digits;
        // The parser would take a sign
        let is_hexadecimal = text.chars().all(|digit| digit.is_ascii_hexdigit());
        is_hexadecimal.then(|| u16::from_str_radix(text, 16).ok())?
    }

    fn enter(&mut self, open: char) -> Scanned<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail(Problem::TooDeep);
        }
        self.expect(open)
    }

    fn leaves(&mut self, end: char) -> Scanned<bool> {
        self.skip_blanks()?;
        if self.peek() != Some(end) {
            return Ok(false);
        }
        self.next();
        self.depth -= 1;
        Ok(true)
    }

    /// A comma, which may be left out before the end.
    fn separate(&mut self, end: char) -> Scanned<()> {
        self.skip_blanks()?;
        match self.peek() {
            Some(next) if next == end => Ok(()),
            Some(_) | None => self.expect(','),
        }
    }

    fn expect(&mut self, wanted: char) -> Scanned<()> {
        if self.peek() != Some(wanted) {
            return self.fail(Problem::Unexpected);
        }
        self.next();
        Ok(())
    }

    /// Spaces and comments.
    fn skip_blanks(&mut self) -> Scanned<()> {
        loop {
            self.take_while(char::is_whitespace);
            let comment = match self.rest() {
                rest if rest.starts_with("//") => Some(rest.find('\n').unwrap_or(rest.len())),
                rest if rest.starts_with("/*") => match rest[2..].find("*/") {
                    Some(length) => Some(length + 4),
                    None => return self.fail(Problem::Unexpected),
                },
                _ => None,
            };
            match comment {
                Some(length) => self.at += length,
                None => return Ok(()),
            }
        }
    }

    fn take_while(&mut self, mut wanted: impl FnMut(char) -> bool) -> &'a str {
        let rest = self.rest();
        let length = rest.find(|next| !wanted(next)).unwrap_or(rest.len());
        self.at += length;
        &rest[..length]
    }

    fn rest(&self) -> &'a str {
        &self.typed[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.at += next.len_utf8();
        Some(next)
    }

    fn fail<T>(&self, problem: Problem) -> Scanned<T> {
        fail_at(problem, self.at)
    }
}

fn fail_at<T>(problem: Problem, at: usize) -> Scanned<T> {
    Err(FilterError { problem, at })
}

fn starts_name(first: char) -> bool {
    first.is_alphabetic() || first == '_' || first == '$'
}

fn continues_name(next: char) -> bool {
    starts_name(next) || next.is_numeric()
}

fn ends_line(next: char) -> bool {
    matches!(next, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Whole numbers stay exact, where a script would round the large ones.
fn number(text: &str) -> Option<Bson> {
    let whole = text
        .parse()
        .map(Bson::Int32)
        .or_else(|_| text.parse().map(Bson::Int64));
    match whole {
        Ok(whole) => Some(whole),
        Err(_) => {
            let number: f64 = text.parse().ok()?;
            number.is_finite().then_some(Bson::Double(number))
        }
    }
}
