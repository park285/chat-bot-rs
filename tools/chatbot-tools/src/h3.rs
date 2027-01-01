use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use chatbot_platform::errorchain::Chain;
use http::{Request, StatusCode, Uri};
use iris_h3::{ClientConfig, ClientOptions, QuicSettings, Response};

use crate::input::read_bounded_file;

pub const MAX_CA_BYTES: u64 = 1 << 20;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const SMOKE_BODY_LIMIT: usize = 4096;

pub type SmokeResponse = (StatusCode, Result<Vec<u8>, iris_h3::Error>);

pub struct Target {
    pub uri: Uri,
    host: String,
    port: u16,
}

impl Target {
    pub fn parse(url: &str) -> Result<Self, String> {
        let uri: Uri = url
            .parse()
            .map_err(|error| format!("parse URL: {error}", error = Chain(&error)))?;
        if uri.scheme_str() != Some("https") {
            return Err(format!("unsupported URL scheme in {url:?}"));
        }
        let host = uri
            .host()
            .ok_or_else(|| "URL has no host".to_owned())?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let port = uri.port_u16().unwrap_or(443);
        Ok(Self { uri, host, port })
    }

    pub fn client(&self, config: ClientConfig, server_name: &str) -> iris_h3::Client {
        let mut options = ClientOptions::new(self.host.as_str(), self.port);
        options.server_name = (!server_name.is_empty()).then(|| server_name.to_owned());
        options.handshake_timeout = Some(HANDSHAKE_TIMEOUT);
        iris_h3::Client::new(config, options)
    }

    pub async fn smoke(
        &self,
        config: &ClientConfig,
        server_name: &str,
        request: Request<Vec<u8>>,
        timeout: Duration,
        operation: &str,
    ) -> Result<SmokeResponse, String> {
        let exchange = async {
            let (parts, body) = request.into_parts();
            let request = Request::from_parts(parts, ());
            let connection = self.connect(config, server_name).await?;
            let mut response = send_once(connection, request, Bytes::from(body)).await?;
            let read = read_prefix(&mut response, SMOKE_BODY_LIMIT).await;
            Ok::<_, iris_h3::Error>((response.head.status, read))
        };
        tokio::time::timeout(timeout, exchange)
            .await
            .map_err(|_| {
                format!(
                    "{operation} over HTTP/3: timed out after {}",
                    envutil::duration::format(timeout)
                )
            })?
            .map_err(|error| format!("{operation} over HTTP/3: {error}", error = Chain(&error)))
    }

    pub async fn connect(
        &self,
        config: &ClientConfig,
        server_name: &str,
    ) -> Result<Arc<iris_h3::Connection>, iris_h3::Error> {
        let addresses = iris_h3::resolve(&self.host, self.port, self.host.contains(':')).await?;
        let name = if server_name.is_empty() {
            self.host.as_str()
        } else {
            server_name
        };
        iris_h3::connect(config, &addresses, name, Some(HANDSHAKE_TIMEOUT))
            .await
            .map(Arc::new)
    }
}

pub fn client_config(ca_file: &Path) -> Result<ClientConfig, String> {
    let pem = read_bounded_file(ca_file, MAX_CA_BYTES)
        .map_err(|error| format!("read ca: {error}", error = Chain(&error)))?;
    let roots = iris_h3::parse_trust_anchors(&pem)
        .map_err(|error| format!("parse ca certificates: {}", Chain(&error)))?;
    if roots.is_empty() {
        return Err("ca file has no PEM certificates".to_owned());
    }
    iris_h3::client_config(&roots, QuicSettings::STACK).map_err(|error| Chain(&error).to_string())
}

pub async fn send_once(
    connection: Arc<iris_h3::Connection>,
    request: Request<()>,
    body: Bytes,
) -> Result<Response, iris_h3::Error> {
    connection
        .send(request.map(|()| http_body_util::Full::new(body)))
        .await
}

pub async fn read_prefix(response: &mut Response, limit: usize) -> Result<Vec<u8>, iris_h3::Error> {
    let mut data = Vec::new();
    while data.len() < limit {
        let Some(chunk) = response.body.next().await? else {
            break;
        };
        let take = chunk.len().min(limit - data.len());
        data.extend_from_slice(&chunk[..take]);
    }
    Ok(data)
}

pub fn trimmed(body: &[u8]) -> String {
    chatbot_platform::plaintext::lossy_string(body)
        .trim()
        .to_owned()
}
