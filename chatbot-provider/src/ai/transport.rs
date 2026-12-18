use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Error)]
#[error("build provider http client")]
pub struct ClientError(#[source] reqwest::Error);

pub fn client(
    connect_timeout: Duration,
    pool_idle_timeout: Duration,
    max_idle_per_host: usize,
) -> Result<reqwest::Client, ClientError> {
    reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .pool_idle_timeout(pool_idle_timeout)
        .pool_max_idle_per_host(max_idle_per_host)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(ClientError)
}
