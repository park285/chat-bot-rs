use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use chatbot::admin::{HEADER_ADMIN_TOKEN, HEADER_ADMIN_USER_ID};
use http::header::CONTENT_TYPE;
use http::{Method, Request};

use super::fixture::JSON;
use crate::h3::{self, Target};
use chatbot::platform::errorchain::Chain;

const ORIGIN: &str = "https://127.0.0.1:31001";
const TIMEOUT: Duration = Duration::from_secs(3);
const BODY_LIMIT: usize = 1 << 20;

type AdminRequest = (Target, Request<()>);

fn admin_request(method: &str, path: &str) -> Result<AdminRequest, String> {
    let method = match method {
        "GET" => Method::GET,
        "POST" => Method::POST,
        _ => return Err("expected GET or POST and a local route".to_owned()),
    };
    if !path.starts_with('/') {
        return Err("expected GET or POST and a local route".to_owned());
    }
    let target = Target::parse(&format!("{ORIGIN}{path}"))
        .map_err(|error| format!("parse local route: {error}"))?;
    let request = Request::builder()
        .method(method)
        .uri(target.uri.clone())
        .header(CONTENT_TYPE, JSON)
        .header(HEADER_ADMIN_USER_ID, "42")
        .header(
            HEADER_ADMIN_TOKEN,
            std::env::var("ADMIN_TOKEN").unwrap_or_default(),
        )
        .body(())
        .map_err(|error| format!("build admin request: {error}", error = Chain(&error)))?;
    Ok((target, request))
}

pub async fn request(method: &str, path: &str, body: &str) -> Result<(), String> {
    let (target, request) = admin_request(method, path)?;
    let config = h3::client_config(Path::new(super::CA_FILE))
        .map_err(|error| format!("open local client: {error}"))?;
    let payload = Bytes::copy_from_slice(body.as_bytes());
    let exchange = async {
        let connection = target.connect(&config, "").await?;
        let mut response = h3::send_once(connection, request, payload).await?;
        eprintln!("HTTP {}", response.head.status.as_u16());
        let read = h3::read_prefix(&mut response, BODY_LIMIT).await;
        Ok::<_, iris_h3::Error>(read)
    };
    let read = tokio::time::timeout(TIMEOUT, exchange)
        .await
        .map_err(|_| {
            format!(
                "request local route: timed out after {}",
                chatbot::platform::duration::format(TIMEOUT)
            )
        })?
        .map_err(|error| format!("request local route: {error}", error = Chain(&error)))?;
    let data =
        read.map_err(|error| format!("copy admin response: {error}", error = Chain(&error)))?;
    let mut out = io::stdout().lock();
    out.write_all(&data)
        .and_then(|()| out.flush())
        .map_err(|error| format!("copy admin response: {error}", error = Chain(&error)))
}
