use std::path::PathBuf;
use std::time::Duration;

use chatbot_provider::config::Config;
use chatbot_provider::openaicompat::OPENAI_BASE_URL;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::redirect::Policy;
use zeroize::Zeroizing;

use super::clients::vertex_credentials;

const TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct Endpoints<'a> {
    pub openai: &'a str,
}

pub(super) const PRODUCTION: Endpoints<'static> = Endpoints {
    openai: OPENAI_BASE_URL,
};

struct Check<'a> {
    name: &'static str,
    base: &'a str,
    key: &'a str,
}

pub(super) fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(Policy::none())
        .pool_max_idle_per_host(0)
        .build()
        .map_err(|_| "AI readiness client could not be built".to_owned())
}

pub(super) async fn check(
    config: &Config,
    client: &reqwest::Client,
    endpoints: &Endpoints<'_>,
    credentials: Option<PathBuf>,
) -> Result<(), String> {
    if config.requires_vertex_credentials() {
        vertex_credentials(credentials).map_err(|error| {
            format!(
                "Vertex AI credentials are not usable: {}",
                chatbot_platform::errorchain::Chain(&error)
            )
        })?;
    }
    if config.requires_openai_client() {
        probe(
            client,
            &Check {
                name: "OpenAI",
                base: endpoints.openai,
                key: config.ai.openai_api_key.expose(),
            },
        )
        .await?;
    }
    Ok(())
}

async fn probe(client: &reqwest::Client, check: &Check<'_>) -> Result<(), String> {
    let failed = || format!("{} authenticated readiness probe failed", check.name);
    let mut raw = Zeroizing::new(String::with_capacity("Bearer ".len() + check.key.len()));
    raw.push_str("Bearer ");
    raw.push_str(check.key);
    let mut header = HeaderValue::from_str(&raw).map_err(|_| failed())?;
    header.set_sensitive(true);
    let response = client
        .get(format!("{}/models", check.base))
        .header(AUTHORIZATION, header)
        .send()
        .await
        .map_err(|_| failed())?;
    let status = response.status();
    drop(response);
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("{}: HTTP {}", failed(), status.as_u16()))
    }
}
