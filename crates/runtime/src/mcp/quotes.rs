/// Tells the texts in JSON from what is around them, one character after the other.
#[derive(Debug, Default)]
pub(super) struct Quotes {
    in_text: bool,
    is_escaped: bool,
}

impl Quotes {
    /// Whether this one comes after the end of every text so far.
    pub(super) fn are_closed_before(&mut self, letter: char) -> bool {
        let were_closed = !self.in_text;
        self.in_text ^= letter == '"' && !self.is_escaped;
        self.is_escaped = self.in_text && letter == '\\' && !self.is_escaped;
        were_closed
    }
}
