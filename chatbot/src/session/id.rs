use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use thiserror::Error;

const ENCODING: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const ENCODED_LEN: usize = 26;
const MAX_TIME_MILLIS: u64 = (1 << 48) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SessionIdError {
    #[error("session id clock out of range")]
    Clock,
    #[error("generate session id entropy")]
    Entropy,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(String);

impl SessionId {
    pub fn generate() -> Result<Self, SessionIdError> {
        let mut entropy = [0_u8; 10];
        SystemRandom::new()
            .fill(&mut entropy)
            .map_err(|_| SessionIdError::Entropy)?;
        session_id_at(SystemTime::now(), entropy).map(Self)
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::is_valid(id).then(|| Self(id.to_owned()))
    }

    pub const fn is_valid(id: &str) -> bool {
        let bytes = id.as_bytes();
        if bytes.len() != ENCODED_LEN || bytes[0] < b'0' || bytes[0] > b'7' {
            return false;
        }
        let mut index = 0;
        while index < bytes.len() {
            if !is_crockford_byte(bytes[index]) {
                return false;
            }
            index += 1;
        }
        true
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl AsRef<str> for SessionId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl PartialEq<str> for SessionId {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for SessionId {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

pub(super) fn session_id_at(at: SystemTime, entropy: [u8; 10]) -> Result<String, SessionIdError> {
    let millis = at
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SessionIdError::Clock)?
        .as_millis();
    if millis > u128::from(MAX_TIME_MILLIS) {
        return Err(SessionIdError::Clock);
    }
    let millis = u64::try_from(millis).map_err(|_| SessionIdError::Clock)?;
    let mut output = [0_u8; ENCODED_LEN];
    encode_time(&mut output[..10], millis);
    encode_entropy(&mut output[10..], entropy);
    Ok(String::from_utf8(output.to_vec()).expect("crockford base32 is ASCII"))
}

const fn is_crockford_byte(byte: u8) -> bool {
    matches!(
        byte.to_ascii_uppercase(),
        b'0'..=b'9' | b'A'..=b'H' | b'J'..=b'K' | b'M'..=b'N' | b'P'..=b'T' | b'V'..=b'Z'
    )
}

fn encode_time(target: &mut [u8], mut millis: u64) {
    for slot in target.iter_mut().rev() {
        *slot = ENCODING[(millis & 0x1f) as usize];
        millis >>= 5;
    }
}

fn encode_entropy(target: &mut [u8], entropy: [u8; 10]) {
    let value = u128::from_be_bytes([
        0, 0, 0, 0, 0, 0, entropy[0], entropy[1], entropy[2], entropy[3], entropy[4], entropy[5],
        entropy[6], entropy[7], entropy[8], entropy[9],
    ]);
    for (index, slot) in target.iter_mut().enumerate() {
        let shift = (15 - index) * 5;
        *slot = ENCODING[((value >> shift) & 0x1f) as usize];
    }
}
