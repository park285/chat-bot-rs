#[derive(Debug, PartialEq, Eq)]
pub enum Item {
    Ident(String),
    Punct(char),
    Str { value: String, line: usize },
}

struct Scanner<'a> {
    chars: std::str::Chars<'a>,
    line: usize,
    items: Vec<Item>,
}

pub fn scan(source: &str) -> Vec<Item> {
    let mut scanner = Scanner {
        chars: source.chars(),
        line: 1,
        items: Vec::new(),
    };
    while let Some(next) = scanner.bump() {
        scanner.item(next);
    }
    scanner.items
}

impl Scanner<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.clone().next()
    }

    fn bump(&mut self) -> Option<char> {
        let next = self.chars.next()?;
        if next == '\n' {
            self.line += 1;
        }
        Some(next)
    }

    fn bump_if(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.bump();
            return true;
        }
        false
    }

    fn item(&mut self, next: char) {
        match next {
            '/' if self.bump_if('/') => self.line_comment(),
            '/' if self.bump_if('*') => self.block_comment(),
            '"' => self.string(),
            '\'' => self.quote(),
            next if next == '_' || next.is_alphabetic() => self.word(next),
            next if next.is_whitespace() || next.is_alphanumeric() => {}
            next => self.items.push(Item::Punct(next)),
        }
    }

    fn line_comment(&mut self) {
        while self.peek().is_some_and(|next| next != '\n') {
            self.bump();
        }
    }

    fn block_comment(&mut self) {
        let mut depth = 1_usize;
        while depth > 0 {
            match self.bump() {
                None => return,
                Some('/') if self.bump_if('*') => depth += 1,
                Some('*') if self.bump_if('/') => depth -= 1,
                Some(_) => {}
            }
        }
    }

    fn word(&mut self, first: char) {
        let mut word = String::from(first);
        while let Some(next) = self
            .peek()
            .filter(|next| *next == '_' || next.is_alphanumeric())
        {
            word.push(next);
            self.bump();
        }
        match (word.as_str(), self.peek()) {
            ("r" | "br" | "cr", Some('"' | '#')) => self.raw(),
            ("b" | "c", Some('"')) => {
                self.bump();
                self.string();
            }
            ("b", Some('\'')) => {
                self.bump();
                self.char_literal();
            }
            _ => self.items.push(Item::Ident(word)),
        }
    }

    fn string(&mut self) {
        let line = self.line;
        let mut value = String::new();
        while let Some(next) = self.bump() {
            match next {
                '"' => break,
                '\\' => self.escape(&mut value),
                next => value.push(next),
            }
        }
        self.items.push(Item::Str { value, line });
    }

    fn escape(&mut self, value: &mut String) {
        match self.bump() {
            Some('n') => value.push('\n'),
            Some('t') => value.push('\t'),
            Some('r') => value.push('\r'),
            Some('0') => value.push('\0'),
            Some('\n') => {
                while self.peek().is_some_and(char::is_whitespace) {
                    self.bump();
                }
            }
            Some('x') => {
                let digits: String = [self.bump(), self.bump()].into_iter().flatten().collect();
                value.extend(
                    u32::from_str_radix(&digits, 16)
                        .ok()
                        .and_then(char::from_u32),
                );
            }
            Some('u') => {
                let mut digits = String::new();
                while let Some(next) = self.bump().filter(|next| *next != '}') {
                    digits.push(next);
                }
                value.extend(
                    u32::from_str_radix(digits.trim_start_matches('{'), 16)
                        .ok()
                        .and_then(char::from_u32),
                );
            }
            Some(other) => value.push(other),
            None => {}
        }
    }

    fn raw(&mut self) {
        let line = self.line;
        let mut hashes = 0_usize;
        while self.bump_if('#') {
            hashes += 1;
        }
        if !self.bump_if('"') {
            return;
        }
        let mut value = String::new();
        while let Some(next) = self.bump() {
            if next == '"' && self.closing(hashes) {
                break;
            }
            value.push(next);
        }
        self.items.push(Item::Str { value, line });
    }

    fn closing(&mut self, hashes: usize) -> bool {
        let mut lookahead = self.chars.clone();
        if (0..hashes).all(|_| lookahead.next() == Some('#')) {
            for _ in 0..hashes {
                self.bump();
            }
            return true;
        }
        false
    }

    fn quote(&mut self) {
        let mut lookahead = self.chars.clone();
        let first = lookahead.next();
        let char_literal = first == Some('\\') || lookahead.next() == Some('\'');
        if char_literal {
            self.char_literal();
        }
    }

    fn char_literal(&mut self) {
        while let Some(next) = self.bump() {
            match next {
                '\\' => {
                    self.bump();
                }
                '\'' => return,
                _ => {}
            }
        }
    }
}

pub fn includes(items: &[Item]) -> impl Iterator<Item = (&str, usize)> {
    items
        .array_windows::<4>()
        .filter_map(|window| match window {
            [
                Item::Ident(name),
                Item::Punct('!'),
                Item::Punct('('),
                Item::Str { value, line },
            ] if name == "include_str" || name == "include_bytes" => Some((value.as_str(), *line)),
            _ => None,
        })
}

pub fn literals(items: &[Item]) -> impl Iterator<Item = (&str, usize)> {
    items.iter().filter_map(|item| match item {
        Item::Str { value, line } => Some((value.as_str(), *line)),
        _ => None,
    })
}
