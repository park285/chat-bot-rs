#[cfg(test)]
mod tests;

use std::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    event_bytes: usize,
    type_bytes: usize,
    data_lines: usize,
}

impl Limits {
    pub const fn new(
        event_bytes: NonZeroUsize,
        type_bytes: NonZeroUsize,
        data_lines: NonZeroUsize,
    ) -> Self {
        Self {
            event_bytes: event_bytes.get(),
            type_bytes: type_bytes.get(),
            data_lines: data_lines.get(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub event_type: Vec<u8>,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("sse: line exceeds {0} bytes: sse: event exceeds limit")]
    Line(usize),
    #[error("sse: event type exceeds {0} bytes: sse: event exceeds limit")]
    EventType(usize),
    #[error("sse: event data exceeds {0} bytes: sse: event exceeds limit")]
    Data(usize),
    #[error("sse: event exceeds {0} data lines: sse: event exceeds limit")]
    DataLines(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Open,
    Closed,
    Done,
}

#[derive(Debug)]
pub struct Decoder {
    buffer: Vec<u8>,
    cursor: usize,
    searched: usize,
    state: State,
    fields: Fields,
}

#[derive(Debug)]
struct Fields {
    limits: Limits,
    pending: Event,
    data_lines: usize,
}

impl Decoder {
    pub const fn new(limits: Limits) -> Self {
        Self {
            buffer: Vec::new(),
            cursor: 0,
            searched: 0,
            state: State::Open,
            fields: Fields {
                limits,
                pending: Event {
                    event_type: Vec::new(),
                    data: Vec::new(),
                },
                data_lines: 0,
            },
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        if self.state == State::Open {
            self.buffer.extend_from_slice(chunk);
        }
    }

    pub fn finish(&mut self) {
        if self.state == State::Open {
            self.state = State::Closed;
        }
    }

    pub fn next_event(&mut self) -> Result<Option<Event>, Error> {
        if self.state == State::Done {
            return Ok(None);
        }
        let next = self.scan();
        if !matches!(next, Ok(Some(_))) {
            self.compact();
        }
        if next.is_err() {
            self.state = State::Done;
        }
        next
    }

    fn scan(&mut self) -> Result<Option<Event>, Error> {
        while let Some(end) = self.next_line_end()? {
            let start = self.cursor;
            self.cursor = end + 1;
            self.searched = self.cursor;
            if let Some(event) = self.fields.apply(line(&self.buffer[start..end]))? {
                return Ok(Some(event));
            }
        }
        if self.state != State::Closed {
            return Ok(None);
        }
        self.state = State::Done;
        let start = self.cursor;
        self.cursor = self.buffer.len();
        if start < self.buffer.len()
            && let Some(event) = self.fields.apply(line(&self.buffer[start..]))?
        {
            return Ok(Some(event));
        }
        Ok(self.fields.take())
    }

    fn next_line_end(&mut self) -> Result<Option<usize>, Error> {
        let limit = self.fields.limits.event_bytes;
        let window_end = self.buffer.len().min(self.cursor + limit);
        if let Some(offset) = self.buffer[self.searched..window_end]
            .iter()
            .position(|byte| *byte == b'\n')
        {
            return Ok(Some(self.searched + offset));
        }
        self.searched = window_end;
        if window_end - self.cursor >= limit {
            return Err(Error::Line(limit));
        }
        Ok(None)
    }

    fn compact(&mut self) {
        if self.cursor > 0 {
            self.buffer.drain(..self.cursor);
            self.searched -= self.cursor;
            self.cursor = 0;
        }
    }
}

impl Fields {
    fn apply(&mut self, line: &[u8]) -> Result<Option<Event>, Error> {
        if line.is_empty() {
            return Ok(self.take());
        }
        self.add(line)?;
        Ok(None)
    }

    fn add(&mut self, line: &[u8]) -> Result<(), Error> {
        if line.first() == Some(&b':') {
            return Ok(());
        }
        let (field, value) = match line.iter().position(|byte| *byte == b':') {
            Some(colon) => (&line[..colon], &line[colon + 1..]),
            None => (line, &[][..]),
        };
        let value = value.strip_prefix(b" ").unwrap_or(value);
        match field {
            b"event" => self.set_type(value),
            b"data" => self.push_data(value),
            _ => Ok(()),
        }
    }

    fn set_type(&mut self, value: &[u8]) -> Result<(), Error> {
        if value.len() > self.limits.type_bytes {
            return Err(Error::EventType(self.limits.type_bytes));
        }
        value.clone_into(&mut self.pending.event_type);
        Ok(())
    }

    fn push_data(&mut self, value: &[u8]) -> Result<(), Error> {
        if self.data_lines >= self.limits.data_lines {
            return Err(Error::DataLines(self.limits.data_lines));
        }
        let separator = usize::from(self.data_lines > 0);
        if separator + value.len() > self.limits.event_bytes - self.pending.data.len() {
            return Err(Error::Data(self.limits.event_bytes));
        }
        if separator == 1 {
            self.pending.data.push(b'\n');
        }
        self.pending.data.extend_from_slice(value);
        self.data_lines += 1;
        Ok(())
    }

    fn take(&mut self) -> Option<Event> {
        let event = std::mem::take(&mut self.pending);
        let had_data = self.data_lines > 0;
        self.data_lines = 0;
        had_data.then_some(event)
    }
}

fn line(raw: &[u8]) -> &[u8] {
    raw.strip_suffix(b"\r").unwrap_or(raw)
}
