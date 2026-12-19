use std::fmt;
use std::path::Path;

#[derive(Clone, Copy, Default)]
pub struct Settings<'a> {
    pub url: &'a str,
    pub username: &'a str,
    pub password: &'a str,
    pub tls_ca_file: Option<&'a Path>,
}

impl fmt::Debug for Settings<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Settings")
            .field("url_configured", &!self.url.is_empty())
            .field("username", &self.username)
            .field("password_configured", &!self.password.is_empty())
            .field("tls_ca_file", &self.tls_ca_file)
            .finish_non_exhaustive()
    }
}
