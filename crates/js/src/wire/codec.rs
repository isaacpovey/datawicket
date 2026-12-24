use super::LENGTH_BYTES;

/// Not a message that the other side sends as long as it works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Broken;

pub(crate) trait Message: Sized {
    fn encode(&self, to: &mut Encoder);
    fn decode(from: &mut Decoder<'_>) -> Result<Self, Broken>;
}

/// The message with its length in front.
pub(crate) fn frame(message: &impl Message) -> Vec<u8> {
    let mut encoder = Encoder(vec![0; LENGTH_BYTES]);
    message.encode(&mut encoder);
    let Encoder(mut frame) = encoder;
    let length = frame.len() - LENGTH_BYTES;
    frame[..LENGTH_BYTES].copy_from_slice(&length.to_le_bytes());
    frame
}

/// What a decoded message may take.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    /// Counted like [`datawicket_core::value::Value::size`]. One byte can become a whole value.
    pub bytes: usize,
    /// Levels of nesting, since decoding and dropping a value takes stack for each.
    pub levels: usize,
}

pub(crate) fn decode<M: Message>(content: &[u8], room: Room) -> Result<M, Broken> {
    let mut decoder = Decoder {
        rest: content,
        room,
    };
    let message = M::decode(&mut decoder)?;
    decoder.rest.is_empty().then_some(message).ok_or(Broken)
}

pub(crate) struct Encoder(Vec<u8>);

impl Encoder {
    pub fn raw(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    pub fn byte(&mut self, byte: u8) {
        self.0.push(byte);
    }

    pub fn length(&mut self, length: usize) {
        self.raw(&length.to_le_bytes());
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        self.length(bytes.len());
        self.raw(bytes);
    }

    pub fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    pub fn list<T>(&mut self, items: &[T], mut encode: impl FnMut(&mut Self, &T)) {
        self.length(items.len());
        for item in items {
            encode(self, item);
        }
    }

    pub fn option<T>(&mut self, item: Option<T>, encode: impl FnOnce(&mut Self, T)) {
        self.byte(u8::from(item.is_some()));
        if let Some(item) = item {
            encode(self, item);
        }
    }
}

pub(crate) struct Decoder<'a> {
    rest: &'a [u8],
    room: Room,
}

impl<'a> Decoder<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Broken> {
        let (taken, rest) = self.rest.split_at_checked(count).ok_or(Broken)?;
        self.rest = rest;
        Ok(taken)
    }

    fn spend(&mut self, bytes: usize) -> Result<(), Broken> {
        self.room.bytes = self.room.bytes.checked_sub(bytes).ok_or(Broken)?;
        Ok(())
    }

    pub fn raw<const N: usize>(&mut self) -> Result<[u8; N], Broken> {
        let (taken, rest) = self.rest.split_first_chunk().ok_or(Broken)?;
        self.rest = rest;
        Ok(*taken)
    }

    pub fn byte(&mut self) -> Result<u8, Broken> {
        self.raw().map(|[byte]| byte)
    }

    pub fn flag(&mut self) -> Result<bool, Broken> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Broken),
        }
    }

    pub fn length(&mut self) -> Result<usize, Broken> {
        self.raw().map(usize::from_le_bytes)
    }

    pub fn bytes(&mut self) -> Result<Vec<u8>, Broken> {
        let length = self.length()?;
        self.spend(length)?;
        self.take(length).map(<[u8]>::to_vec)
    }

    pub fn text(&mut self) -> Result<String, Broken> {
        String::from_utf8(self.bytes()?).or(Err(Broken))
    }

    pub fn list<T>(
        &mut self,
        mut decode: impl FnMut(&mut Self) -> Result<T, Broken>,
    ) -> Result<Vec<T>, Broken> {
        let count = self.length()?;
        self.spend(count.checked_mul(size_of::<T>()).ok_or(Broken)?)?;
        // A list that grows takes more than was counted for it
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            items.push(decode(self)?);
        }
        Ok(items)
    }

    pub fn option<T>(
        &mut self,
        decode: impl FnOnce(&mut Self) -> Result<T, Broken>,
    ) -> Result<Option<T>, Broken> {
        self.flag()?.then(|| decode(self)).transpose()
    }

    /// Decodes something that is one level further in.
    pub fn nested<T>(
        &mut self,
        decode: impl FnOnce(&mut Self) -> Result<T, Broken>,
    ) -> Result<T, Broken> {
        let levels = self.room.levels;
        self.room.levels = levels.checked_sub(1).ok_or(Broken)?;
        let decoded = decode(self);
        self.room.levels = levels;
        decoded
    }
}
