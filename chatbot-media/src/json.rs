use std::borrow::Cow;
use std::collections::HashSet;

const MAX_DEPTH: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalid;

pub type Members<'a> = Vec<(Cow<'a, str>, &'a str)>;

enum Frame<'a> {
    Array,
    Object(HashSet<Cow<'a, str>>),
}

struct Scanner<'a> {
    text: &'a str,
    position: usize,
}

pub fn validate(text: &str) -> Result<(), Invalid> {
    let mut scanner = Scanner::new(text);
    scanner.skip_value()?;
    scanner.finish()
}

pub fn object_members(text: &str) -> Result<Members<'_>, Invalid> {
    let mut scanner = Scanner::new(text);
    scanner.expect(b'{')?;
    let mut names = HashSet::new();
    let mut members = Vec::new();
    if !scanner.consume_if(b'}') {
        loop {
            let name = scanner.unique_name(&mut names)?;
            scanner.expect(b':')?;
            members.push((name, scanner.raw_value()?));
            if scanner.close_or_continue(b'}')? {
                break;
            }
        }
    }
    scanner.finish()?;
    Ok(members)
}

pub fn array_elements(text: &str) -> Result<Vec<&str>, Invalid> {
    let mut scanner = Scanner::new(text);
    scanner.expect(b'[')?;
    let mut elements = Vec::new();
    if !scanner.consume_if(b']') {
        loop {
            elements.push(scanner.raw_value()?);
            if scanner.close_or_continue(b']')? {
                break;
            }
        }
    }
    scanner.finish()?;
    Ok(elements)
}

pub fn declares_member(text: &str, wanted: &str) -> bool {
    let mut scanner = Scanner::new(text);
    if scanner.expect(b'{').is_err() || scanner.consume_if(b'}') {
        return false;
    }
    let mut names = HashSet::new();
    loop {
        match scanner.unique_name(&mut names) {
            Ok(name) if name == wanted => return true,
            Ok(_) => {}
            Err(Invalid) => return false,
        }
        let skipped = scanner.expect(b':').and_then(|()| scanner.skip_value());
        if skipped.is_err() || !matches!(scanner.close_or_continue(b'}'), Ok(false)) {
            return false;
        }
    }
}

pub fn struct_members(text: &str) -> Result<Option<Members<'_>>, Invalid> {
    if text.trim_matches([' ', '\t', '\n', '\r']) == "null" {
        return Ok(None);
    }
    object_members(text).map(Some)
}

pub fn member<'a>(members: &Members<'a>, key: &str) -> Option<&'a str> {
    members
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, raw)| *raw)
}

pub fn field<T: Default>(
    members: &Members<'_>,
    key: &str,
    decode: impl Fn(&str) -> Option<T>,
) -> Option<T> {
    member(members, key).map_or_else(|| Some(T::default()), decode)
}

pub fn decode_bool(raw: &str) -> Option<bool> {
    match raw {
        "true" => Some(true),
        "false" | "null" => Some(false),
        _ => None,
    }
}

pub fn decode_nullable_integer(raw: &str) -> Option<Option<i64>> {
    if raw == "null" {
        return Some(None);
    }
    decode_integer(raw).map(Some)
}

pub fn decode_integer_or_zero(raw: &str) -> Option<i64> {
    decode_nullable_integer(raw).map(Option::unwrap_or_default)
}

pub fn decode_string(raw: &str) -> Option<String> {
    if raw == "null" {
        return Some(String::new());
    }
    let mut scanner = Scanner::new(raw);
    if scanner.peek() != Some(b'"') {
        return None;
    }
    let value = scanner.string().ok()?;
    scanner.finish().ok()?;
    Some(value.into_owned())
}

pub fn decode_integer(raw: &str) -> Option<i64> {
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

impl<'a> Scanner<'a> {
    const fn new(text: &'a str) -> Self {
        Self { text, position: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.position).copied()
    }

    fn whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.position += 1;
        }
    }

    fn consume_if(&mut self, byte: u8) -> bool {
        self.whitespace();
        let found = self.peek() == Some(byte);
        if found {
            self.position += 1;
        }
        found
    }

    fn expect(&mut self, byte: u8) -> Result<(), Invalid> {
        if self.consume_if(byte) {
            Ok(())
        } else {
            Err(Invalid)
        }
    }

    fn finish(&mut self) -> Result<(), Invalid> {
        self.whitespace();
        if self.position == self.text.len() {
            Ok(())
        } else {
            Err(Invalid)
        }
    }

    fn close_or_continue(&mut self, close: u8) -> Result<bool, Invalid> {
        if self.consume_if(b',') {
            return Ok(false);
        }
        self.expect(close).map(|()| true)
    }

    fn unique_name(&mut self, names: &mut HashSet<Cow<'a, str>>) -> Result<Cow<'a, str>, Invalid> {
        self.whitespace();
        if self.peek() != Some(b'"') {
            return Err(Invalid);
        }
        let name = self.string()?;
        if names.insert(name.clone()) {
            Ok(name)
        } else {
            Err(Invalid)
        }
    }

    fn raw_value(&mut self) -> Result<&'a str, Invalid> {
        self.whitespace();
        let start = self.position;
        self.skip_value()?;
        Ok(&self.text[start..self.position])
    }

    fn skip_value(&mut self) -> Result<(), Invalid> {
        let mut stack = Vec::new();
        loop {
            if self.open(&mut stack)? {
                continue;
            }
            if !self.close(&mut stack)? {
                return Ok(());
            }
        }
    }

    fn open(&mut self, stack: &mut Vec<Frame<'a>>) -> Result<bool, Invalid> {
        self.whitespace();
        let frame = match self.peek() {
            Some(b'{') => Frame::Object(HashSet::new()),
            Some(b'[') => Frame::Array,
            _ => return self.scalar().map(|()| false),
        };
        if stack.len() == MAX_DEPTH {
            return Err(Invalid);
        }
        let close = if matches!(frame, Frame::Array) {
            b']'
        } else {
            b'}'
        };
        self.position += 1;
        if self.consume_if(close) {
            return Ok(false);
        }
        stack.push(frame);
        self.enter_member(stack)?;
        Ok(true)
    }

    fn close(&mut self, stack: &mut Vec<Frame<'a>>) -> Result<bool, Invalid> {
        while let Some(frame) = stack.last() {
            let close = if matches!(frame, Frame::Array) {
                b']'
            } else {
                b'}'
            };
            if !self.close_or_continue(close)? {
                self.enter_member(stack)?;
                return Ok(true);
            }
            stack.pop();
        }
        Ok(false)
    }

    fn enter_member(&mut self, stack: &mut [Frame<'a>]) -> Result<(), Invalid> {
        if let Some(Frame::Object(names)) = stack.last_mut() {
            self.unique_name(names)?;
            self.expect(b':')?;
        }
        Ok(())
    }

    fn scalar(&mut self) -> Result<(), Invalid> {
        match self.peek().ok_or(Invalid)? {
            b'"' => self.string().map(drop),
            b'-' | b'0'..=b'9' => self.number(),
            b't' => self.literal("true"),
            b'f' => self.literal("false"),
            b'n' => self.literal("null"),
            _ => Err(Invalid),
        }
    }

    fn literal(&mut self, word: &str) -> Result<(), Invalid> {
        if self.text[self.position..].starts_with(word) {
            self.position += word.len();
            Ok(())
        } else {
            Err(Invalid)
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.position += 1;
        }
        self.position - start
    }

    fn number(&mut self) -> Result<(), Invalid> {
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        match self.peek() {
            Some(b'0') => self.position += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(Invalid),
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            if self.digits() == 0 {
                return Err(Invalid);
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if self.digits() == 0 {
                return Err(Invalid);
            }
        }
        Ok(())
    }

    fn string(&mut self) -> Result<Cow<'a, str>, Invalid> {
        self.position += 1;
        let start = self.position;
        loop {
            match self.peek().ok_or(Invalid)? {
                b'"' => {
                    let text = &self.text[start..self.position];
                    self.position += 1;
                    return Ok(Cow::Borrowed(text));
                }
                b'\\' => return self.escaped(start).map(Cow::Owned),
                0x00..=0x1F => return Err(Invalid),
                _ => self.position += 1,
            }
        }
    }

    fn escaped(&mut self, mut start: usize) -> Result<String, Invalid> {
        let mut output = String::new();
        loop {
            match self.peek().ok_or(Invalid)? {
                b'"' => {
                    output.push_str(&self.text[start..self.position]);
                    self.position += 1;
                    return Ok(output);
                }
                b'\\' => {
                    output.push_str(&self.text[start..self.position]);
                    self.position += 1;
                    output.push(self.escape()?);
                    start = self.position;
                }
                0x00..=0x1F => return Err(Invalid),
                _ => self.position += 1,
            }
        }
    }

    fn escape(&mut self) -> Result<char, Invalid> {
        let byte = self.peek().ok_or(Invalid)?;
        self.position += 1;
        Ok(match byte {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{08}',
            b'f' => '\u{0C}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => return self.unicode_escape(),
            _ => return Err(Invalid),
        })
    }

    fn hex4(&mut self) -> Result<u32, Invalid> {
        let digits = self
            .text
            .get(self.position..self.position + 4)
            .ok_or(Invalid)?;
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Invalid);
        }
        self.position += 4;
        u32::from_str_radix(digits, 16).map_err(|_| Invalid)
    }

    fn unicode_escape(&mut self) -> Result<char, Invalid> {
        let first = self.hex4()?;
        if (0xDC00..=0xDFFF).contains(&first) {
            return Err(Invalid);
        }
        if !(0xD800..=0xDBFF).contains(&first) {
            return char::from_u32(first).ok_or(Invalid);
        }
        if !self.text[self.position..].starts_with("\\u") {
            return Err(Invalid);
        }
        self.position += 2;
        let second = self.hex4()?;
        if !(0xDC00..=0xDFFF).contains(&second) {
            return Err(Invalid);
        }
        char::from_u32(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)).ok_or(Invalid)
    }
}
