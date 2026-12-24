use std::ops::Range;

/// What the brackets and quotes in front of the cursor say about it.
pub struct Before {
    /// What is still open, the innermost last.
    pub open: Vec<Open>,
    pub at: At,
    /// The last word or sign.
    last: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Open {
    Parenthesis,
    /// Of an `if` and the like, which a statement follows.
    Condition,
    Bracket,
    Object,
    Block,
    /// `${` in a template.
    Substitution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    Code,
    Text {
        /// Where its first quote is.
        start: usize,
        role: TextRole,
    },
    /// In a comment, a pattern or the text of a template.
    Elsewhere,
}

/// What a text is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRole {
    Key,
    Value,
}

/// More than a script that is being typed leaves open inside a bracket that it closes. Without an
/// end, a long row of brackets that do not fit would be followed again for each of them.
const MOST_UNCLOSED: usize = 20;

struct Scanner<'a> {
    text: &'a str,
    offset: usize,
    open: Vec<Open>,
    /// The last word or sign that is not white space or a comment.
    last: Range<usize>,
}

impl Before {
    /// Only looks at what is in front of the cursor.
    pub fn find(text: &str, cursor: usize) -> Self {
        let mut scanner = Scanner {
            text: &text[..cursor],
            offset: 0,
            open: vec![],
            last: 0..0,
        };
        let mut at = At::Code;
        while at == At::Code && scanner.offset < cursor {
            at = scanner.step();
        }
        Self {
            open: scanner.open,
            at,
            last: scanner.last,
        }
    }

    /// Whether what comes next is the name of a field.
    pub fn is_key(&self, text: &str) -> bool {
        self.at == At::Code && is_key((self.open.last(), &text[self.last.clone()]))
    }
}

fn is_key((open, before): (Option<&Open>, &str)) -> bool {
    open == Some(&Open::Object) && matches!(before, "{" | ",")
}

impl Scanner<'_> {
    /// Goes past one thing. Anything but code means that the text ended in it.
    fn step(&mut self) -> At {
        let rest = &self.text[self.offset..];
        let Some(first) = rest.chars().next() else {
            return At::Code;
        };
        match first {
            _ if first.is_whitespace() => self.offset += first.len_utf8(),
            _ if rest.starts_with("//") => return self.skip_past("\n", At::Elsewhere),
            _ if rest.starts_with("/*") => {
                self.offset += 2;
                return self.skip_past("*/", At::Elsewhere);
            }
            '"' | '\'' => return self.text_literal(),
            '`' => {
                self.offset += 1;
                return self.template();
            }
            '/' if self.can_start_pattern() => return self.pattern(),
            _ if is_name(first) => {
                let length = rest.find(|it| !is_name(it)).unwrap_or(rest.len());
                self.take(length);
            }
            _ => return self.sign(first),
        }
        At::Code
    }

    fn take(&mut self, length: usize) {
        self.last = self.offset..self.offset + length;
        self.offset += length;
    }

    fn skip_past(&mut self, end: &str, open: At) -> At {
        match self.text[self.offset..].find(end) {
            Some(found) => {
                self.offset += found + end.len();
                At::Code
            }
            None => {
                self.offset = self.text.len();
                open
            }
        }
    }

    fn sign(&mut self, sign: char) -> At {
        let opened = match sign {
            '(' if matches!(self.before(), "if" | "while" | "for" | "with") => {
                Some(Open::Condition)
            }
            '(' => Some(Open::Parenthesis),
            '[' => Some(Open::Bracket),
            '{' if self.starts_value() => Some(Open::Object),
            '{' => Some(Open::Block),
            _ => None,
        };
        self.open.extend(opened);
        self.take(sign.len_utf8());
        match sign {
            ')' => self.close(&[Open::Parenthesis, Open::Condition]),
            ']' => self.close(&[Open::Bracket]),
            '}' if self.open.last() == Some(&Open::Substitution) => {
                self.open.pop();
                return self.template();
            }
            '}' => self.close(&[Open::Object, Open::Block]),
            _ => {}
        }
        At::Code
    }

    /// Something that was never closed ends with what is around it.
    fn close(&mut self, closed: &[Open]) {
        let mut inside = self.open.iter().rev().take(MOST_UNCLOSED);
        if let Some(unclosed) = inside.position(|open| closed.contains(open)) {
            self.open.truncate(self.open.len() - unclosed - 1);
        }
    }

    fn before(&self) -> &str {
        &self.text[self.last.clone()]
    }

    /// Whether a brace here is for an object.
    fn starts_value(&self) -> bool {
        let before = self.before();
        matches!(before, "return" | "typeof" | "in" | "of")
            || before.ends_with(|last| "([{,:=?&|+".contains(last)) && before != "{"
    }

    fn text_literal(&mut self) -> At {
        let start = self.offset;
        let role = match is_key((self.open.last(), self.before())) {
            true => TextRole::Key,
            false => TextRole::Value,
        };
        match text_end(self.text, start) {
            TextEnd::Closed(end) | TextEnd::Broken(end) => {
                self.take(end - start);
                At::Code
            }
            TextEnd::Missing => {
                self.offset = self.text.len();
                At::Text { start, role }
            }
        }
    }

    fn template(&mut self) -> At {
        let mut rest = self.text[self.offset..].char_indices();
        while let Some((at, next)) = rest.next() {
            match next {
                '\\' => _ = rest.next(),
                '`' => {
                    self.last = self.offset + at..self.offset + at + 1;
                    self.offset += at + 1;
                    return At::Code;
                }
                '$' if rest.as_str().starts_with('{') => {
                    self.last = self.offset + at..self.offset + at + 2;
                    self.offset += at + 2;
                    self.open.push(Open::Substitution);
                    return At::Code;
                }
                _ => {}
            }
        }
        self.offset = self.text.len();
        At::Elsewhere
    }

    /// A slash after a value divides.
    fn can_start_pattern(&self) -> bool {
        let before = self.before();
        let is_value = before.ends_with(|last| is_name(last) || ")]}\"'`".contains(last));
        !is_value || matches!(before, "return" | "typeof" | "case" | "in" | "of")
    }

    fn pattern(&mut self) -> At {
        let mut in_class = false;
        let mut rest = self.text[self.offset + 1..].char_indices();
        while let Some((at, next)) = rest.next() {
            match next {
                '\\' => _ = rest.next(),
                '[' => in_class = true,
                ']' => in_class = false,
                // It was not a pattern
                '\n' => {
                    self.take(1);
                    return At::Code;
                }
                '/' if !in_class => {
                    self.take(at + 2);
                    return At::Code;
                }
                _ => {}
            }
        }
        self.offset = self.text.len();
        At::Elsewhere
    }
}

pub enum TextEnd {
    /// Behind its last quote.
    Closed(usize),
    /// At the end of its line, without a quote.
    Broken(usize),
    /// The source ends in it.
    Missing,
}

/// Where a text ends that starts with the quote at `start`.
pub fn text_end(source: &str, start: usize) -> TextEnd {
    let mut rest = source[start..].char_indices();
    let quote = rest.next().map(|(_, quote)| quote);
    while let Some((at, next)) = rest.next() {
        match next {
            '\\' => _ = rest.next(),
            '\n' => return TextEnd::Broken(start + at),
            _ if Some(next) == quote => return TextEnd::Closed(start + at + 1),
            _ => {}
        }
    }
    TextEnd::Missing
}

/// Whether it can be in a name that needs no quotes.
pub fn is_name(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '$')
}

/// Whether it can be written behind a dot.
pub fn is_identifier(name: &str) -> bool {
    let is_plain = |it: char| it.is_ascii_alphanumeric() || matches!(it, '_' | '$');
    name.chars().all(is_plain) && name.starts_with(|first: char| !first.is_ascii_digit())
}
