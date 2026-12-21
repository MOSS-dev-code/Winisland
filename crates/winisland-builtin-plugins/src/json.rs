// Modified by MOSS-dev-code, 2026-12;
//! The built-in plugins share this bounded JSON reader for assistant arguments
//! and persisted data instead of depending on a JSON crate.

const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Json {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        let Json::Object(entries) = self else {
            return None;
        };
        entries
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn as_u64(&self) -> Option<u64> {
        let Json::Number(value) = self else {
            return None;
        };
        if !value.is_finite() || *value < 0.0 || value.fract() != 0.0 {
            return None;
        }
        (*value <= u64::MAX as f64).then_some(*value as u64)
    }

    pub(crate) fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(values) => Some(values),
            _ => None,
        }
    }
}

pub(crate) fn parse(text: &str) -> Result<Json, String> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        offset: 0,
    };
    parser.skip_space();
    let value = parser.value(0)?;
    parser.skip_space();
    if parser.offset != parser.bytes.len() {
        return Err("Unexpected text after JSON value".into());
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl Parser<'_> {
    fn skip_space(&mut self) {
        while self
            .bytes
            .get(self.offset)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            self.offset += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.offset).copied()
    }

    fn take(&mut self, byte: u8) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.offset += 1;
            Ok(())
        } else {
            Err("Invalid JSON punctuation".into())
        }
    }

    fn literal(&mut self, text: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.offset..self.offset + text.len()) == Some(text) {
            self.offset += text.len();
            Ok(())
        } else {
            Err("Invalid JSON value".into())
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return Err("JSON value is nested too deeply".into());
        }
        self.skip_space();
        match self.peek() {
            Some(b'n') => {
                self.literal(b"null")?;
                Ok(Json::Null)
            }
            Some(b't') => {
                self.literal(b"true")?;
                Ok(Json::Bool(true))
            }
            Some(b'f') => {
                self.literal(b"false")?;
                Ok(Json::Bool(false))
            }
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'[') => self.array(depth),
            Some(b'{') => self.object(depth),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err("Invalid JSON value".into()),
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, String> {
        self.take(b'[')?;
        let mut values = Vec::new();
        self.skip_space();
        if self.peek() == Some(b']') {
            self.offset += 1;
            return Ok(Json::Array(values));
        }
        loop {
            values.push(self.value(depth + 1)?);
            if values.len() > 1024 {
                return Err("JSON array is too large".into());
            }
            self.skip_space();
            match self.peek() {
                Some(b',') => self.offset += 1,
                Some(b']') => {
                    self.offset += 1;
                    return Ok(Json::Array(values));
                }
                _ => return Err("Invalid JSON array".into()),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, String> {
        self.take(b'{')?;
        let mut entries = Vec::new();
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.offset += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_space();
            let key = self.string()?;
            self.skip_space();
            self.take(b':')?;
            let value = self.value(depth + 1)?;
            entries.push((key, value));
            if entries.len() > 1024 {
                return Err("JSON object is too large".into());
            }
            self.skip_space();
            match self.peek() {
                Some(b',') => self.offset += 1,
                Some(b'}') => {
                    self.offset += 1;
                    return Ok(Json::Object(entries));
                }
                _ => return Err("Invalid JSON object".into()),
            }
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.offset;
        if self.peek() == Some(b'-') {
            self.offset += 1;
        }
        while self.peek().is_some_and(|byte| {
            byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-')
        }) {
            self.offset += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.offset])
            .map_err(|_| "Invalid JSON number")?;
        let value = text
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or("Invalid JSON number")?;
        Ok(Json::Number(value))
    }

    fn string(&mut self) -> Result<String, String> {
        self.take(b'"')?;
        let mut out = Vec::new();
        loop {
            let byte = self.peek().ok_or("Unterminated JSON string")?;
            self.offset += 1;
            match byte {
                b'"' => return String::from_utf8(out).map_err(|_| "Invalid JSON text".into()),
                b'\\' => {
                    let escape = self.peek().ok_or("Unterminated JSON escape")?;
                    self.offset += 1;
                    match escape {
                        b'"' | b'\\' | b'/' => out.push(escape),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xd800..=0xdbff).contains(&first) {
                                if self.peek() != Some(b'\\') {
                                    return Err("Invalid JSON surrogate pair".into());
                                }
                                self.offset += 1;
                                if self.peek() != Some(b'u') {
                                    return Err("Invalid JSON surrogate pair".into());
                                }
                                self.offset += 1;
                                let second = self.hex4()?;
                                if !(0xdc00..=0xdfff).contains(&second) {
                                    return Err("Invalid JSON surrogate pair".into());
                                }
                                0x10000
                                    + ((u32::from(first) - 0xd800) << 10)
                                    + (u32::from(second) - 0xdc00)
                            } else {
                                u32::from(first)
                            };
                            let character =
                                char::from_u32(code).ok_or("Invalid JSON Unicode escape")?;
                            let mut encoded = [0_u8; 4];
                            out.extend_from_slice(character.encode_utf8(&mut encoded).as_bytes());
                        }
                        _ => return Err("Invalid JSON escape".into()),
                    }
                }
                0..=0x1f => return Err("Control character in JSON string".into()),
                other => out.push(other),
            }
        }
    }

    fn hex4(&mut self) -> Result<u16, String> {
        let digits = self
            .bytes
            .get(self.offset..self.offset + 4)
            .ok_or("Incomplete JSON Unicode escape")?;
        self.offset += 4;
        let text = std::str::from_utf8(digits).map_err(|_| "Invalid JSON Unicode escape")?;
        u16::from_str_radix(text, 16).map_err(|_| "Invalid JSON Unicode escape".into())
    }
}

pub(crate) fn string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if character < '\u{20}' => {
                out.push_str(&format!("\\u{:04x}", u32::from(character)));
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}
