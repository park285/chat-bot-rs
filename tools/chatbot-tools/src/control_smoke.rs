use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use http::{Method, Request};

use crate::h3::{self, Target};

const TIMEOUT: Duration = Duration::from_secs(10);

pub fn main(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!(
            "http3-control-smoke takes no arguments; configure it with IRIS_BASE_URL, IRIS_H3_CA_FILE and IRIS_H3_SERVER_NAME"
        );
        return ExitCode::from(2);
    }
    crate::console::finish(crate::console::block_on(run()))
}

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}

async fn run() -> Result<(), String> {
    let base_url = env("IRIS_BASE_URL");
    let base_url = base_url.trim_end_matches('/');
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
        .body(Vec::new())
        .map_err(|error| format!("create /ready request: {error}", error = Chain(&error)))?;
    let (status, body) = target
        .smoke(&config, &server_name, request, TIMEOUT, "GET /ready")
        .await?;
    let body =
        body.map_err(|error| format!("read response body: {error}", error = Chain(&error)))?;
    let text = h3::trimmed(&body);
    if status != http::StatusCode::OK {
        return Err(format!("GET /ready status={} body={text}", status.as_u16()));
    }
    crate::console::print_line(&format!(
        "HTTP/3 /ready ok: status={} body={text}",
        status.as_u16()
    ))
}
