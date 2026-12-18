use std::borrow::Cow;
use std::fmt;

use super::Error;

pub(super) const MAX_ROWS: usize = 5000;
pub(super) const MAX_COLUMNS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteError {
    Bare,
    Unbalanced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError {
    pub start_line: usize,
    pub line: usize,
    pub column: usize,
    pub kind: QuoteError,
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.start_line != self.line {
            write!(formatter, "record on line {}; ", self.start_line)?;
        }
        write!(
            formatter,
            "parse error on line {}, column {}: ",
            self.line, self.column
        )?;
        formatter.write_str(match self.kind {
            QuoteError::Bare => "bare \" in non-quoted-field",
            QuoteError::Unbalanced => "extraneous or missing \" in quoted-field",
        })
    }
}

pub(super) fn normalize(source: &str) -> Result<Vec<u8>, Error> {
    let records = read_all(source).map_err(Error::Csv)?;
    if records.is_empty() {
        return Err(Error::CsvEmpty);
    }
    if records.len() > MAX_ROWS {
        return Err(Error::CsvTooManyRows);
    }
    if let Some(row) = records.iter().position(|record| record.len() > MAX_COLUMNS) {
        return Err(Error::CsvTooManyColumns(row));
    }
    let mut output = String::with_capacity(source.len() + records.len());
    for record in &records {
        write_record(&mut output, record);
    }
    Ok(output.into_bytes())
}

fn write_record(output: &mut String, record: &[String]) {
    for (index, field) in record.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        let field = escape_spreadsheet_formula(field);
        if needs_quotes(&field) {
            output.push('"');
            output.push_str(&field.replace('"', "\"\""));
            output.push('"');
        } else {
            output.push_str(&field);
        }
    }
    output.push('\n');
}

fn needs_quotes(field: &str) -> bool {
    field == "\\."
        || field.contains(['\n', '\r', '"', ','])
        || field.chars().next().is_some_and(char::is_whitespace)
}

fn escape_spreadsheet_formula(value: &str) -> Cow<'_, str> {
    let trimmed = value.trim_start_matches(is_formula_padding);
    if trimmed.starts_with(['=', '+', '-', '@']) {
        Cow::Owned(format!("'{value}"))
    } else {
        Cow::Borrowed(value)
    }
}

const fn is_formula_padding(character: char) -> bool {
    character.is_whitespace()
        || matches!(
            character,
            '\u{feff}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}'
        )
}

fn read_all(source: &str) -> Result<Vec<Vec<String>>, ParseError> {
    let mut lines = Lines {
        rest: source,
        number: 0,
    };
    let mut records = Vec::new();
    while let Some(line) = lines.next_record_line() {
        records.push(Record::new(&mut lines, line).read()?);
    }
    Ok(records)
}

struct Lines<'a> {
    rest: &'a str,
    number: usize,
}

impl<'a> Lines<'a> {
    fn next_line(&mut self) -> Option<Cow<'a, str>> {
        if self.rest.is_empty() {
            return None;
        }
        self.number += 1;
        let end = self
            .rest
            .find('\n')
            .map_or(self.rest.len(), |index| index + 1);
        let (line, rest) = self.rest.split_at(end);
        self.rest = rest;
        Some(if let Some(body) = line.strip_suffix("\r\n") {
            Cow::Owned(format!("{body}\n"))
        } else if line.ends_with('\n') {
            Cow::Borrowed(line)
        } else {
            Cow::Borrowed(line.strip_suffix('\r').unwrap_or(line))
        })
    }

    fn next_record_line(&mut self) -> Option<Cow<'a, str>> {
        loop {
            let line = self.next_line()?;
            if !line.is_empty() && line != "\n" {
                return Some(line);
            }
        }
    }
}

enum Step {
    NextField,
    Done,
}

struct Record<'r, 'a> {
    lines: &'r mut Lines<'a>,
    line: Cow<'a, str>,
    at: usize,
    column: usize,
    position_line: usize,
    start_line: usize,
    buffer: String,
    ends: Vec<usize>,
}

impl<'r, 'a> Record<'r, 'a> {
    const fn new(lines: &'r mut Lines<'a>, line: Cow<'a, str>) -> Self {
        let start_line = lines.number;
        Self {
            lines,
            line,
            at: 0,
            column: 1,
            position_line: start_line,
            start_line,
            buffer: String::new(),
            ends: Vec::new(),
        }
    }

    fn read(mut self) -> Result<Vec<String>, ParseError> {
        loop {
            let step = if self.rest().starts_with('"') {
                self.quoted_field()?
            } else {
                self.plain_field()?
            };
            if matches!(step, Step::Done) {
                break;
            }
        }
        let mut start = 0;
        Ok(self
            .ends
            .iter()
            .map(|&end| {
                let field = self.buffer[start..end].to_owned();
                start = end;
                field
            })
            .collect())
    }

    fn rest(&self) -> &str {
        &self.line[self.at..]
    }

    const fn error(&self, line: usize, column: usize, kind: QuoteError) -> ParseError {
        ParseError {
            start_line: self.start_line,
            line,
            column,
            kind,
        }
    }

    fn plain_field(&mut self) -> Result<Step, ParseError> {
        let rest = &self.line[self.at..];
        let comma = rest.find(',');
        let field = comma.map_or_else(
            || rest.strip_suffix('\n').unwrap_or(rest),
            |index| &rest[..index],
        );
        if let Some(quote) = field.find('"') {
            return Err(self.error(self.lines.number, self.column + quote, QuoteError::Bare));
        }
        self.buffer.push_str(field);
        self.ends.push(self.buffer.len());
        let Some(index) = comma else {
            return Ok(Step::Done);
        };
        self.at += index + 1;
        self.column += index + 1;
        Ok(Step::NextField)
    }

    fn quoted_field(&mut self) -> Result<Step, ParseError> {
        self.at += 1;
        self.column += 1;
        loop {
            if let Some(step) = self.quoted_segment()? {
                return Ok(step);
            }
        }
    }

    fn quoted_segment(&mut self) -> Result<Option<Step>, ParseError> {
        if let Some(quote) = self.rest().find('"') {
            return self.after_quote(quote);
        }
        if self.rest().is_empty() {
            return Err(self.error(self.position_line, self.column, QuoteError::Unbalanced));
        }
        self.continue_on_next_line();
        Ok(None)
    }

    fn after_quote(&mut self, quote: usize) -> Result<Option<Step>, ParseError> {
        let end = self.at + quote;
        self.buffer.push_str(&self.line[self.at..end]);
        self.at = end + 1;
        self.column += quote + 1;
        let rest = self.rest();
        if rest.starts_with('"') {
            self.buffer.push('"');
            self.at += 1;
            self.column += 1;
            return Ok(None);
        }
        if rest.starts_with(',') {
            self.at += 1;
            self.column += 1;
            self.ends.push(self.buffer.len());
            return Ok(Some(Step::NextField));
        }
        if rest.is_empty() || rest == "\n" {
            self.ends.push(self.buffer.len());
            return Ok(Some(Step::Done));
        }
        Err(self.error(self.lines.number, self.column - 1, QuoteError::Unbalanced))
    }

    fn continue_on_next_line(&mut self) {
        let rest_len = self.line.len() - self.at;
        self.buffer.push_str(&self.line[self.at..]);
        self.column += rest_len;
        self.line = self.lines.next_line().unwrap_or(Cow::Borrowed(""));
        self.at = 0;
        if !self.line.is_empty() {
            self.position_line += 1;
            self.column = 1;
        }
    }
}
