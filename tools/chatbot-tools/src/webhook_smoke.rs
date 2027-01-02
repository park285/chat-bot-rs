use std::io;
use std::path::Path;
use std::process::ExitCode;

use chatbot_platform::errorchain::Chain;
use chatbot_platform::jsonstrict::JsonObject;
use http::header::CONTENT_TYPE;
use http::{Method, Request};
use iris_client::HEADER_IRIS_MESSAGE_ID;
use serde::Deserialize;

use crate::flags::{self, Flag, Nanos, Options};
use crate::h3::{self, Target};

const STDIN_LIMIT: u64 = 1 << 20;

struct WebhookOptions {
    url: String,
    ca: String,
    server_name: String,
    token_env: String,
    message_id: String,
    timeout: Nanos,
}

impl Default for WebhookOptions {
    fn default() -> Self {
        Self {
            url: "https://127.0.0.1:31001/webhook/iris".to_owned(),
            ca: String::new(),
            server_name: String::new(),
            token_env: "IRIS_WEBHOOK_TOKEN".to_owned(),
            message_id: String::new(),
            timeout: Nanos(20_000_000_000),
        }
    }
}

impl Options for WebhookOptions {
    const NAME: &'static str = "http3-webhook-smoke";
    const FLAGS: &'static [Flag] = &[
        Flag {
            name: "url",
            kind: "string",
            default: "\"https://127.0.0.1:31001/webhook/iris\"",
            usage: "HTTP/3 webhook URL",
        },
        Flag {
            name: "ca",
            kind: "string",
            default: "",
            usage: "PEM CA file",
        },
        Flag {
            name: "server-name",
            kind: "string",
            default: "",
            usage: "TLS server name override",
        },
        Flag {
            name: "token-env",
            kind: "string",
            default: "\"IRIS_WEBHOOK_TOKEN\"",
            usage: "environment variable containing the webhook signing secret",
        },
        Flag {
            name: "message-id",
            kind: "string",
            default: "",
            usage: "optional X-Iris-Message-Id value; must match stdin JSON messageId",
        },
        Flag {
            name: "timeout",
            kind: "duration",
            default: "20s",
            usage: "request timeout",
        },
    ];

    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        match name {
            "url" => value.clone_into(&mut self.url),
            "ca" => value.clone_into(&mut self.ca),
            "server-name" => value.clone_into(&mut self.server_name),
            "token-env" => value.clone_into(&mut self.token_env),
            "message-id" => value.clone_into(&mut self.message_id),
            _ => self.timeout = flags::duration(value)?,
        }
        Ok(())
    }
}

pub fn main(args: &[String]) -> ExitCode {
    let options = match flags::parse_flags::<WebhookOptions>(args) {
        Ok((options, _)) => options,
        Err(code) => return code,
    };
    crate::console::finish(crate::console::block_on(run(options)))
}

async fn run(options: WebhookOptions) -> Result<(), String> {
    if options.ca.is_empty() {
        return Err("-ca is required".to_owned());
    }
    let timeout = options
        .timeout
        .positive()
        .ok_or_else(|| "-timeout must be positive".to_owned())?;
    let token = std::env::var(&options.token_env).unwrap_or_default();
    let token = token.trim();
    if token.is_empty() {
        return Err(format!("{} is required", options.token_env));
    }
    let body = crate::input::read_bounded(io::stdin().lock(), STDIN_LIMIT)
        .map_err(|error| format!("read stdin: {error}", error = Chain(&error)))?;
    let message_id = message_id(&body, &options.message_id)?;
    let config = h3::client_config(Path::new(&options.ca))?;
    let target = Target::parse(&options.url).map_err(|error| format!("create request: {error}"))?;
    let request = signed(&target, &message_id, token, body)?;
    let outcome = target
        .smoke(
            &config,
            &options.server_name,
            request,
            timeout,
            "POST webhook",
        )
        .await?;
    report(&message_id, outcome)
}

fn signed(
    target: &Target,
    message_id: &str,
    token: &str,
    body: Vec<u8>,
) -> Result<Request<Vec<u8>>, String> {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(target.uri.clone())
        .header(CONTENT_TYPE, "application/json")
        .header(HEADER_IRIS_MESSAGE_ID, message_id)
        .body(body)
        .map_err(|error| format!("create request: {error}", error = Chain(&error)))?;
    iris_client::webhooksign::sign_request(&mut request, token)
        .map_err(|error| format!("sign request: {error}", error = Chain(&error)))?;
    Ok(request)
}

fn report(message_id: &str, (status, body): h3::SmokeResponse) -> Result<(), String> {
    let body = body.map_err(|error| format!("read response: {error}", error = Chain(&error)))?;
    let text = h3::trimmed(&body);
    if !status.is_success() {
        return Err(format!(
            "POST webhook status={} body={text}",
            status.as_u16()
        ));
    }
    crate::console::print_line(&format!(
        "HTTP/3 webhook ok: status={} message_id={message_id} body={text}",
        status.as_u16()
    ))
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "messageId", default)]
    message_id: Option<String>,
}

pub fn message_id(body: &[u8], requested: &str) -> Result<String, String> {
    if body.trim_ascii().is_empty() {
        return Err("stdin JSON body is required".to_owned());
    }
    let invalid = || "stdin must be valid JSON with a string messageId".to_owned();
    let payload: Option<JsonObject<Payload>> =
        chatbot_platform::jsonstrict::from_slice(body).map_err(|_| invalid())?;
    let id = payload
        .and_then(|JsonObject(payload)| payload.message_id)
        .unwrap_or_default();
    let id = id.trim();
    if id.is_empty() {
        return Err("stdin JSON messageId is required".to_owned());
    }
    if !requested.is_empty() && requested.trim() != id {
        return Err("-message-id must match stdin JSON messageId".to_owned());
    }
    Ok(id.to_owned())
}
