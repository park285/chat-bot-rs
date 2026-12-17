const NEWLINE_MARK: char = '\u{23ce}';
const TRUNCATION_MARK: &str = " \u{2026}[truncated]";

pub fn sanitize_context(value: &str, max_chars: usize) -> String {
    sanitize_counted(value, max_chars).0
}

pub(super) fn sanitize_counted(value: &str, max_chars: usize) -> (String, usize) {
    if max_chars == 0 {
        return (String::new(), 0);
    }
    let mut writer = Writer::new(max_chars);
    let mut examined = 0_usize;
    let mut after_carriage_return = false;
    for value in value.chars() {
        examined += value.len_utf8();
        let written = match value {
            '\n' if after_carriage_return => Some(()),
            '\r' | '\n' => {
                writer.newline();
                Some(())
            }
            '<' => writer.push('\u{ff1c}'),
            '>' => writer.push('\u{ff1e}'),
            '&' => writer.push('\u{ff06}'),
            value if value.is_whitespace() => {
                writer.space();
                Some(())
            }
            value if value.is_control() => continue,
            value => writer.push(value),
        };
        after_carriage_return = value == '\r';
        if written.is_none() {
            break;
        }
    }
    (writer.finish(), examined)
}

struct Writer {
    text: String,
    written: usize,
    limit: usize,
    gap: Option<usize>,
    truncated: bool,
}

impl Writer {
    const fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            written: 0,
            limit,
            gap: None,
            truncated: false,
        }
    }

    fn space(&mut self) {
        self.gap.get_or_insert(0);
    }

    fn newline(&mut self) {
        *self.gap.get_or_insert(0) += 1;
    }

    fn push(&mut self, value: char) -> Option<()> {
        if let Some(newlines) = self.gap.take()
            && !self.text.is_empty()
        {
            self.emit(' ')?;
            for _ in 0..newlines {
                self.emit(NEWLINE_MARK)?;
                self.emit(' ')?;
            }
        }
        self.emit(value)
    }

    fn emit(&mut self, value: char) -> Option<()> {
        if self.written == self.limit {
            self.truncated = true;
            return None;
        }
        self.text.push(value);
        self.written += 1;
        Some(())
    }

    fn finish(mut self) -> String {
        if self.truncated {
            self.text.push_str(TRUNCATION_MARK);
        }
        self.text
    }
}
