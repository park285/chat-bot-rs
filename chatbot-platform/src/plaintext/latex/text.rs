use super::expression::{Parser, line_end, parse_math};
use super::value::{MAX_MATH_DEPTH, MathValue, Parsed, Traits, Unsupported};

pub(super) const TEXT_COMMANDS: [&str; 11] = [
    "text",
    "textbf",
    "textit",
    "textrm",
    "textsf",
    "texttt",
    "textnormal",
    "textup",
    "textmd",
    "mbox",
    "emph",
];
const TEXT_ESCAPES: &[u8] = b"{}%$#_& ";

impl Parser<'_> {
    pub(super) fn text_argument(&mut self, depth: usize) -> Parsed<MathValue> {
        self.skip_spaces();
        if depth > MAX_MATH_DEPTH || self.peek() != Some(b'{') {
            return Err(Unsupported);
        }
        self.pos += 1;
        let mut text = String::new();
        while let Some(byte) = self.peek() {
            if byte == b'}' {
                self.pos += 1;
                return Ok(MathValue::traited(text, Traits::TEXT_MODE));
            }
            self.text_atom(byte, depth, &mut text)?;
        }
        Err(Unsupported)
    }

    fn text_atom(&mut self, byte: u8, depth: usize, text: &mut String) -> Parsed<()> {
        match byte {
            b'{' => text.push_str(&self.text_argument(depth + 1)?.text),
            b'\\' => {
                self.pos += 1;
                text.push_str(&self.text_escape(depth)?);
            }
            b'$' => {
                self.pos += 1;
                text.push_str(&self.text_math(depth)?);
            }
            b'%' => {
                self.pos += 1;
                self.text_percent(text);
            }
            b'~' => {
                self.pos += 1;
                text.push(' ');
            }
            b'\0' | b'#' => return Err(Unsupported),
            _ => {
                if let Some((ch, size)) = self.current() {
                    text.push(ch);
                    self.pos += size;
                }
            }
        }
        Ok(())
    }

    fn text_escape(&mut self, depth: usize) -> Parsed<String> {
        match self.peek() {
            Some(next) if next.is_ascii_alphabetic() => self.text_command(depth),
            Some(next) if TEXT_ESCAPES.contains(&next) => {
                self.pos += 1;
                Ok(char::from(next).to_string())
            }
            _ => Err(Unsupported),
        }
    }

    fn text_math(&mut self, depth: usize) -> Parsed<String> {
        let bytes = self.input.as_bytes();
        let start = self.pos;
        while self.pos < bytes.len() && bytes[self.pos] != b'$' {
            if bytes[self.pos] == b'\\' && self.pos + 1 < bytes.len() {
                self.pos += 1;
            }
            self.pos += 1;
        }
        if self.pos >= bytes.len() {
            return Err(Unsupported);
        }
        let value = parse_math(&self.input[start..self.pos], depth + 1)?;
        self.pos += 1;
        Ok(value.text)
    }

    fn text_percent(&mut self, text: &mut String) {
        let bytes = self.input.as_bytes();
        if self.pos > 1 && bytes[self.pos - 2].is_ascii_digit() {
            text.push('%');
        } else {
            self.pos = line_end(bytes, self.pos);
        }
    }

    fn text_command(&mut self, depth: usize) -> Parsed<String> {
        match self.command_name() {
            name if TEXT_COMMANDS.contains(&name) => Ok(self.text_argument(depth + 1)?.text),
            "quad" | "qquad" | "enspace" | "space" => Ok(" ".to_owned()),
            _ => Err(Unsupported),
        }
    }
}
