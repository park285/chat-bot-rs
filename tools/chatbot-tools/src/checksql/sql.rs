#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    pub line: usize,
    pub quoted: bool,
}

impl Token {
    fn word(text: &str, line: usize) -> Self {
        Self {
            text: text.to_ascii_lowercase(),
            line,
            quoted: false,
        }
    }

    const fn quoted(text: String, line: usize) -> Self {
        Self {
            text,
            line,
            quoted: true,
        }
    }
}

const fn ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

const fn ident_continue(byte: u8) -> bool {
    ident_start(byte) || byte.is_ascii_digit()
}

fn word_at(source: &[u8], at: usize) -> Option<usize> {
    let rest = &source[at..];
    match rest {
        [b'-', b'-', ..] => Some(
            at + rest
                .iter()
                .position(|byte| *byte == b'\n')
                .unwrap_or(rest.len()),
        ),
        [b'/', b'*', ..] => Some(at + 2),
        [b'\'' | b'"' | b'.' | b';' | b'(' | b')' | b',', ..] => Some(at + 1),
        [first, ..] if ident_start(*first) => Some(
            at + 1
                + rest[1..]
                    .iter()
                    .take_while(|byte| ident_continue(**byte) || **byte == b'$')
                    .count(),
        ),
        _ => None,
    }
}

fn next_word(source: &[u8], from: usize) -> Option<(usize, usize)> {
    (from..source.len()).find_map(|at| word_at(source, at).map(|end| (at, end)))
}

fn newlines(bytes: &[u8]) -> usize {
    bytes.split(|byte| *byte == b'\n').count() - 1
}

fn block_comment_end(source: &[u8], from: usize, line: usize) -> Result<usize, String> {
    source[from..]
        .array_windows::<2>()
        .position(|pair| pair == b"*/")
        .map(|offset| from + offset + 2)
        .ok_or_else(|| format!("unterminated SQL comment at line {line}"))
}

fn quoted_token(source: &[u8], start: usize, line: usize) -> Result<(Token, usize), String> {
    let quote = source[start];
    let mut at = start + 1;
    while at < source.len() {
        if source[at] == quote {
            if source.get(at + 1) == Some(&quote) {
                at += 2;
                continue;
            }
            let value = if quote == b'"' {
                String::from_utf8_lossy(&source[start + 1..at]).replace("\"\"", "\"")
            } else {
                String::new()
            };
            return Ok((Token::quoted(value, line), at + 1));
        }
        at += 1;
    }
    Err(format!("unterminated SQL quote at line {line}"))
}

pub fn lex(text: &str, mut line: usize) -> Result<Vec<Token>, String> {
    let source = text.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some((start, mut end)) = next_word(source, at) {
        line += newlines(&source[at..start]);
        match &source[start..end] {
            [b'-', b'-', ..] => {}
            b"/*" => end = block_comment_end(source, end, line)?,
            b"'" | b"\"" => {
                let (token, next) = quoted_token(source, start, line)?;
                tokens.push(token);
                end = next;
            }
            word => tokens.push(Token::word(&String::from_utf8_lossy(word), line)),
        }
        line += newlines(&source[start..end]);
        at = end;
    }
    Ok(tokens)
}

pub fn matches(tokens: &[Token], at: usize, words: &[&str]) -> bool {
    tokens.get(at..at + words.len()).is_some_and(|window| {
        window
            .iter()
            .zip(words)
            .all(|(token, word)| !token.quoted && token.text == *word)
    })
}

pub fn table_name(tokens: &[Token], mut at: usize) -> String {
    if matches(tokens, at, &["if", "not", "exists"]) {
        at += 3;
    }
    let Some(name) = tokens.get(at) else {
        return String::new();
    };
    match tokens.get(at + 2) {
        Some(table) if matches(tokens, at + 1, &["."]) => {
            if name.text == "main" {
                table.text.clone()
            } else {
                format!("{}.{}", name.text, table.text)
            }
        }
        _ => name.text.clone(),
    }
}

fn after_conflict_clause(tokens: &[Token], at: usize) -> usize {
    let present = ["rollback", "abort", "replace", "fail", "ignore"]
        .iter()
        .any(|action| matches(tokens, at, &["or", action]));
    if present { at + 2 } else { at }
}

pub fn write_target(tokens: &[Token], at: usize) -> Option<String> {
    if matches(tokens, at, &["update"]) {
        return Some(table_name(tokens, after_conflict_clause(tokens, at + 1)));
    }
    if matches(tokens, at, &["delete", "from"]) {
        return Some(table_name(tokens, at + 2));
    }
    let into = if matches(tokens, at, &["insert"]) {
        after_conflict_clause(tokens, at + 1)
    } else if matches(tokens, at, &["replace"]) && (at == 0 || !matches(tokens, at - 1, &["or"])) {
        at + 1
    } else {
        return None;
    };
    matches(tokens, into, &["into"]).then(|| table_name(tokens, into + 1))
}
