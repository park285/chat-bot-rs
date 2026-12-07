use std::path::PathBuf;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::redirect::Policy;
use zeroize::Zeroizing;

use super::clients::vertex_credentials;
use crate::config::{ChatProvider, Config};
use crate::openaicompat::{DEEPSEEK_BASE_URL, OPENAI_BASE_URL};

const TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct Endpoints<'a> {
    pub openai: &'a str,
    pub deepseek: &'a str,
}

pub(super) const PRODUCTION: Endpoints<'static> = Endpoints {
    openai: OPENAI_BASE_URL,
    deepseek: DEEPSEEK_BASE_URL,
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
    if matches!(config.chat.provider, ChatProvider::Vertex) {
        vertex_credentials(credentials).map_err(|error| {
            format!(
                "Vertex AI credentials are not usable: {}",
                crate::platform::errorchain::Chain(&error)
            )
        })?;
    }
    let checks = [
        config.requires_openai_client().then_some(Check {
            name: "OpenAI",
            base: endpoints.openai,
            key: config.ai.openai_api_key.expose(),
        }),
        matches!(config.chat.provider, ChatProvider::DeepSeek).then_some(Check {
            name: "DeepSeek",
            base: endpoints.deepseek,
            key: config.ai.deepseek_api_key.expose(),
        }),
    ];
    for check in checks.into_iter().flatten() {
        probe(client, &check).await?;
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
