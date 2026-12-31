use super::*;

impl Tokens {
    #[must_use]
    pub const fn from_sdk(credentials: SdkCredentials) -> Self {
        Self {
            credentials,
            fetch_timeout: FETCH_TIMEOUT,
        }
    }

    #[must_use]
    pub const fn with_fetch_timeout(mut self, fetch_timeout: Duration) -> Self {
        self.fetch_timeout = fetch_timeout;
        self
    }
}
