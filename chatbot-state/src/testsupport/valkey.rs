#[cfg(test)]
mod tests;

use std::env;
use std::fmt::Write as _;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use redis::aio::ConnectionManager;

const ADDR_ENV: &str = "TEST_VALKEY_ADDR";
const OWNER_TOKEN_ENV: &str = "TEST_VALKEY_OWNER_TOKEN";
const ALLOW_EXTERNAL_ENV: &str = "ALLOW_EXTERNAL_TEST_VALKEY";
const OWNER_SENTINEL_KEY: &str = "ci:ephemeral-valkey:owner-token";

pub async fn connect() -> Option<ConnectionManager> {
    let addr = env::var(ADDR_ENV).unwrap_or_default();
    let addr = addr.trim();
    if addr.is_empty() {
        eprintln!("{ADDR_ENV} not set, skipping real Valkey test");
        return None;
    }
    let client = redis::Client::open(format!("redis://{addr}"))
        .unwrap_or_else(|error| panic!("connect real Valkey {addr}: {error}"));
    let mut connection = client
        .get_connection_manager()
        .await
        .unwrap_or_else(|error| panic!("connect real Valkey {addr}: {error}"));
    let sentinel = redis::cmd("GET")
        .arg(OWNER_SENTINEL_KEY)
        .query_async::<Option<String>>(&mut connection)
        .await
        .map_err(|error| error.to_string());
    if let Err(problem) = Ownership::from_env().validate(sentinel) {
        panic!("{problem}");
    }
    Some(connection)
}

pub fn key(base: &str) -> String {
    let test = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_owned();
    let mut random = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut random)
        .expect("fill random key suffix");
    random
        .iter()
        .fold(format!("{base}:{test}:"), |mut key, byte| {
            write!(key, "{byte:02x}").expect("format key suffix");
            key
        })
}

struct Ownership {
    expected_token: String,
    allow_external: bool,
}

impl Ownership {
    fn from_env() -> Self {
        Self {
            expected_token: env::var(OWNER_TOKEN_ENV)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            allow_external: env::var(ALLOW_EXTERNAL_ENV).is_ok_and(|value| value == "true"),
        }
    }

    fn validate(&self, sentinel: Result<Option<String>, String>) -> Result<(), String> {
        if self.expected_token.is_empty() {
            return if self.allow_external {
                Ok(())
            } else {
                Err(format!(
                    "valkeytest: unproven Valkey ownership; use scripts/ci/lib/ephemeral-valkey.sh or opt in to a dedicated disposable server with {ALLOW_EXTERNAL_ENV}=true"
                ))
            };
        }
        match sentinel {
            Err(error) => Err(format!("valkeytest: read ownership sentinel: {error}")),
            Ok(None) => Err("valkeytest: read ownership sentinel: key is missing".to_owned()),
            Ok(Some(token)) if token == self.expected_token => Ok(()),
            Ok(Some(_)) => Err("valkeytest: ownership sentinel mismatch".to_owned()),
        }
    }
}
