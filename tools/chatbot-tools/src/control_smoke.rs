use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use http::{Method, Request};

use crate::h3::{self, Target};

const TIMEOUT: Duration = Duration::from_secs(10);
const BODY_LIMIT: usize = 4096;

pub fn main(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!(
            "http3-control-smoke takes no arguments; configure it with IRIS_BASE_URL, IRIS_H3_CA_FILE and IRIS_H3_SERVER_NAME"
        );
        return ExitCode::from(2);
    }
    let outcome = crate::block_on(run())
        .map_err(|error| format!("start runtime: {error}", error = Chain(&error)));
    crate::finish(outcome.and_then(|outcome| outcome))
}

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}

async fn run() -> Result<(), String> {
    let base_url = env("IRIS_BASE_URL").trim_end_matches('/').to_owned();
    let ca_file = env("IRIS_H3_CA_FILE");
    let server_name = env("IRIS_H3_SERVER_NAME");
    if base_url.is_empty() || ca_file.is_empty() {
        return Err("IRIS_BASE_URL and IRIS_H3_CA_FILE are required".to_owned());
    }
    let config = h3::client_config(Path::new(&ca_file))
        .map_err(|error| format!("create HTTP/3 client: {error}"))?;
    let target = Target::parse(&format!("{base_url}/ready"))
        .map_err(|error| format!("create /ready request: {error}"))?;
    let request = Request::builder()
        .method(Method::GET)
        .uri(target.uri.clone())
        .body(())
        .map_err(|error| format!("create /ready request: {error}", error = Chain(&error)))?;
    let exchange = async {
        let connection = target.connect(&config, &server_name).await?;
        let mut response = h3::send_once(connection, request, bytes::Bytes::new()).await?;
        let body = h3::read_prefix(&mut response, BODY_LIMIT).await;
        Ok::<_, iris_h3::Error>((h3::status(&response), body))
    };
    let (status, body) = tokio::time::timeout(TIMEOUT, exchange)
        .await
        .map_err(|_| {
            format!(
                "GET /ready over HTTP/3: timed out after {}",
                chatbot_platform::duration::format(TIMEOUT)
            )
        })?
        .map_err(|error| format!("GET /ready over HTTP/3: {error}", error = Chain(&error)))?;
    let body =
        body.map_err(|error| format!("read response body: {error}", error = Chain(&error)))?;
    let text = h3::trimmed(&body);
    if status != http::StatusCode::OK {
        return Err(format!("GET /ready status={} body={text}", status.as_u16()));
    }
    crate::print_line(&format!(
        "HTTP/3 /ready ok: status={} body={text}",
        status.as_u16()
    ))
}
