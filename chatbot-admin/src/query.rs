use chatbot_platform::weburl::percent_decode;

pub const MAX_QUERY_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryError {
    TooLong,
    Malformed,
}

#[derive(Debug, Default)]
pub struct Query {
    pairs: Vec<(String, String)>,
    malformed: bool,
}

impl Query {
    pub(super) fn parse(raw: Option<&str>) -> Result<Self, QueryError> {
        let raw = raw.unwrap_or_default();
        if raw.len() > MAX_QUERY_BYTES {
            return Err(QueryError::TooLong);
        }
        let mut query = Self::default();
        for part in raw.split('&').filter(|part| !part.is_empty()) {
            match decode_pair(part) {
                Some(pair) => query.pairs.push(pair),
                None => query.malformed = true,
            }
        }
        Ok(query)
    }

    pub(super) fn strict(raw: Option<&str>) -> Result<Self, QueryError> {
        let query = Self::parse(raw)?;
        if query.malformed {
            return Err(QueryError::Malformed);
        }
        Ok(query)
    }

    pub(super) fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    pub(super) fn only(&self, key: &str) -> Option<&str> {
        match self.pairs.as_slice() {
            [(name, value)] if name == key => Some(value),
            _ => None,
        }
    }
}

fn decode_pair(part: &str) -> Option<(String, String)> {
    if part.contains(';') {
        return None;
    }
    let (key, value) = part.split_once('=').unwrap_or((part, ""));
    Some((decode(key)?, decode(value)?))
}

fn decode(text: &str) -> Option<String> {
    let spaced = text.replace('+', " ");
    String::from_utf8(percent_decode(&spaced)?).ok()
}
