use std::collections::HashMap;

use super::expression::{Parser, line_end, percent_is_literal};
use super::value::{MAX_MATH_DEPTH, MathValue, Parsed, Unsupported};

#[derive(Clone, Copy)]
enum Marker {
    Begin,
    End,
}

impl Marker {
    fn at(tail: &[u8]) -> Option<Self> {
        if tail.starts_with(b"\\begin{") {
            Some(Self::Begin)
        } else if tail.starts_with(b"\\end{") {
            Some(Self::End)
        } else {
            None
        }
    }

    const fn len(self) -> usize {
        match self {
            Self::Begin => "\\begin".len(),
            Self::End => "\\end".len(),
        }
    }
}

pub fn environment_ends(input: &str) -> HashMap<usize, usize> {
    let mut scan = EnvironmentScan {
        input,
        ends: HashMap::new(),
        stack: Vec::new(),
    };
    let mut index = 0;
    while index < input.len() {
        index = scan.advance(index) + 1;
    }
    scan.ends
}

struct EnvironmentScan<'a> {
    input: &'a str,
    ends: HashMap<usize, usize>,
    stack: Vec<(usize, &'a str)>,
}

impl EnvironmentScan<'_> {
    fn advance(&mut self, index: usize) -> usize {
        let bytes = self.input.as_bytes();
        if bytes[index] == b'%'
            && !self.stack.is_empty()
            && !percent_is_literal(self.input, index, "")
        {
            return line_end(bytes, index);
        }
        match Marker::at(&bytes[index..]) {
            Some(marker) => self.command(index, marker),
            None if bytes[index] == b'\\' => index + 1,
            None => index,
        }
    }

    fn command(&mut self, start: usize, marker: Marker) -> usize {
        let mut parser = Parser::at(self.input, start + marker.len());
        let Ok(name) = parser.raw_group() else {
            self.stack.clear();
            return start + 1;
        };
        match marker {
            Marker::Begin => {
                if self.stack.len() >= MAX_MATH_DEPTH {
                    self.stack.clear();
                }
                self.stack.push((start, name));
            }
            Marker::End => self.close(name, parser.pos),
        }
        parser.pos - 1
    }

    fn close(&mut self, name: &str, after: usize) {
        match self.stack.last() {
            Some(&(opened, open_name)) if open_name == name => {
                self.stack.pop();
                let mut scripts = Parser::at(self.input, after);
                if scripts.scripts(MathValue::atom(""), 0).is_ok() {
                    self.ends.insert(opened, scripts.pos);
                }
            }
            _ => self.stack.clear(),
        }
    }
}

pub(super) fn environment_closing(input: &str, name: &str) -> Parsed<(usize, usize)> {
    let bytes = input.as_bytes();
    let mut stack = vec![name];
    let mut index = 0;
    while index < bytes.len() {
        let Some(marker) = Marker::at(&bytes[index..]) else {
            index = skip_unmarked(input, index);
            continue;
        };
        let mut parser = Parser::at(input, index + marker.len());
        let current = parser.raw_group()?;
        if nest(&mut stack, marker, current)? {
            return Ok((index, parser.pos));
        }
        index = parser.pos;
    }
    Err(Unsupported)
}

fn skip_unmarked(input: &str, index: usize) -> usize {
    let bytes = input.as_bytes();
    match bytes[index] {
        b'%' if !percent_is_literal(input, index, "") => line_end(bytes, index) + 1,
        b'\\' => index + 2,
        _ => index + 1,
    }
}

fn nest<'a>(stack: &mut Vec<&'a str>, marker: Marker, name: &'a str) -> Parsed<bool> {
    match marker {
        Marker::Begin => {
            stack.push(name);
            if stack.len() > MAX_MATH_DEPTH {
                Err(Unsupported)
            } else {
                Ok(false)
            }
        }
        Marker::End if stack.last() == Some(&name) => {
            stack.pop();
            Ok(stack.is_empty())
        }
        Marker::End => Err(Unsupported),
    }
}
