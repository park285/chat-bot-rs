mod tally;
#[cfg(test)]
mod tests;

use std::net::ToSocketAddrs;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http::{Method, Request};
use tokio::time::Instant;

use self::tally::{End, Measurement, Run, Tally};
use crate::flags::{self, Flag, Nanos, Options};
use crate::h3::{self, Target};
use chatbot::platform::errorchain::Chain;

const BODY_LIMIT: usize = 1 << 20;
const MAX_CONCURRENCY: i64 = 4096;

struct LoadOptions {
    url: String,
    ca: String,
    server_name: String,
    transport: String,
    duration: Nanos,
    concurrency: i64,
    timeout: Nanos,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            url: String::new(),
            ca: String::new(),
            server_name: String::new(),
            transport: "h3".to_owned(),
            duration: Nanos(30_000_000_000),
            concurrency: 8,
            timeout: Nanos(10_000_000_000),
        }
    }
}

impl Options for LoadOptions {
    const NAME: &'static str = "http3-loadtest";
    const FLAGS: &'static [Flag] = &[
        Flag {
            name: "url",
            kind: "string",
            default: "",
            usage: "HTTP/3 URL to GET",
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
            name: "transport",
            kind: "string",
            default: "\"h3\"",
            usage: "transport: h3 or http1",
        },
        Flag {
            name: "duration",
            kind: "duration",
            default: "30s",
            usage: "test duration",
        },
        Flag {
            name: "concurrency",
            kind: "int",
            default: "8",
            usage: "concurrent workers",
        },
        Flag {
            name: "timeout",
            kind: "duration",
            default: "10s",
            usage: "per-request timeout",
        },
    ];

    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        match name {
            "url" => value.clone_into(&mut self.url),
            "ca" => value.clone_into(&mut self.ca),
            "server-name" => value.clone_into(&mut self.server_name),
            "transport" => value.clone_into(&mut self.transport),
            "duration" => self.duration = flags::duration(value)?,
            "concurrency" => self.concurrency = flags::int(value)?,
            _ => self.timeout = flags::duration(value)?,
        }
        Ok(())
    }
}

struct Plan {
    url: String,
    transport: String,
    duration: Duration,
    concurrency: usize,
    timeout: Duration,
}

enum Transport {
    H3(Arc<iris_h3::Client>, Target),
    Http1(reqwest::Client, url::Url),
}

pub fn main(args: &[String]) -> ExitCode {
    let options = match crate::parse_flags::<LoadOptions>(args) {
        Ok((options, _)) => options,
        Err(code) => return code,
    };
    let outcome = validate(&options).and_then(|plan| {
        let transport = transport(&options, &plan)?;
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("start runtime: {error}", error = Chain(&error)))
            .map(|runtime| runtime.block_on(run(plan, transport)))
    });
    match outcome {
        Ok(code) => code,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn validate(options: &LoadOptions) -> Result<Plan, String> {
    if options.url.is_empty() {
        return Err("-url is required".to_owned());
    }
    if options.concurrency <= 0 {
        return Err("-concurrency must be positive".to_owned());
    }
    if options.concurrency > MAX_CONCURRENCY {
        return Err(format!("-concurrency must be at most {MAX_CONCURRENCY}"));
    }
    let duration = options
        .duration
        .positive()
        .ok_or_else(|| "-duration must be positive".to_owned())?;
    let timeout = options
        .timeout
        .positive()
        .ok_or_else(|| "-timeout must be positive".to_owned())?;
    Ok(Plan {
        url: options.url.clone(),
        transport: options.transport.clone(),
        duration,
        concurrency: usize::try_from(options.concurrency)
            .map_err(|_| "-concurrency is out of range".to_owned())?,
        timeout,
    })
}

fn transport(options: &LoadOptions, plan: &Plan) -> Result<Transport, String> {
    match plan.transport.as_str() {
        "h3" | "http3" => {
            if options.ca.is_empty() {
                return Err("-ca is required for h3".to_owned());
            }
            let config = h3::client_config(Path::new(&options.ca))?;
            let target =
                Target::parse(&plan.url).map_err(|error| format!("create request: {error}"))?;
            let client = target.client(config, &options.server_name);
            Ok(Transport::H3(Arc::new(client), target))
        }
        "http1" | "http" => http1(options, &plan.url),
        name => Err(format!("unsupported transport: {name}")),
    }
}

fn http1(options: &LoadOptions, url: &str) -> Result<Transport, String> {
    let mut builder = reqwest::Client::builder().http1_only();
    if !options.ca.is_empty() {
        let pem = crate::read_bounded_file(Path::new(&options.ca), h3::MAX_CA_BYTES)
            .map_err(|error| format!("read ca: {error}", error = Chain(&error)))?;
        let roots = reqwest::Certificate::from_pem_bundle(&pem)
            .ok()
            .filter(|roots| !roots.is_empty())
            .ok_or_else(|| "ca file has no PEM certificates".to_owned())?;
        builder = builder.tls_certs_only(roots);
    }
    let mut target = url::Url::parse(url)
        .map_err(|error| format!("create request: {error}", error = Chain(&error)))?;
    if !options.server_name.is_empty() {
        let host = target.host_str().unwrap_or_default();
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let port = target.port_or_known_default().unwrap_or(443);
        let address = (host, port)
            .to_socket_addrs()
            .ok()
            .and_then(|mut addresses| addresses.next())
            .ok_or_else(|| format!("resolve {host}:{port}"))?;
        target
            .set_host(Some(&options.server_name))
            .map_err(|error| format!("create request: {error}", error = Chain(&error)))?;
        builder = builder.resolve(&options.server_name, address);
    }
    builder
        .build()
        .map(|client| Transport::Http1(client, target))
        .map_err(|error| format!("build HTTP/1 client: {error}", error = Chain(&error)))
}

async fn run(plan: Plan, transport: Transport) -> ExitCode {
    let transport = Arc::new(transport);
    let tally = Arc::new(Mutex::new(Tally::default()));
    let started = Instant::now();
    let stop = started + plan.duration;
    let mut workers = tokio::task::JoinSet::new();
    for _ in 0..plan.concurrency {
        let (transport, tally) = (Arc::clone(&transport), Arc::clone(&tally));
        let timeout = plan.timeout;
        workers.spawn(async move {
            while Instant::now() < stop {
                let measured = measure(&transport, timeout).await;
                tally
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .record(measured);
            }
        });
    }
    let worker_errors = finish_workers(workers).await;
    let elapsed = started.elapsed();
    if let Transport::H3(client, _) = transport.as_ref() {
        client.close().await;
    }
    let tally = tally.lock().unwrap_or_else(PoisonError::into_inner);
    let run = Run {
        transport: &plan.transport,
        url: &plan.url,
        duration: plan.duration,
        concurrency: plan.concurrency,
    };
    for line in tally.summary(&run, elapsed) {
        println!("{line}");
    }
    if worker_errors > 0 {
        eprintln!("worker_errors={worker_errors}");
        return ExitCode::FAILURE;
    }
    if tally.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn finish_workers(mut workers: tokio::task::JoinSet<()>) -> usize {
    let mut failures = 0;
    while let Some(result) = workers.join_next().await {
        if result.is_err() {
            failures += 1;
        }
    }
    failures
}

async fn measure(transport: &Transport, timeout: Duration) -> Measurement {
    let start = Instant::now();
    let mut measured = Measurement::default();
    let exchange = async {
        match transport {
            Transport::H3(client, target) => {
                h3_exchange(client, target, start, &mut measured).await
            }
            Transport::Http1(client, target) => {
                http1_exchange(client, target, start, &mut measured).await
            }
        }
    };
    measured.end = match tokio::time::timeout(timeout, exchange).await {
        Ok(Ok(end)) => end,
        Ok(Err(error)) => End::Failure(error),
        Err(_) => End::Timeout(timeout),
    };
    measured.elapsed = start.elapsed();
    measured
}

async fn h3_exchange(
    client: &iris_h3::Client,
    target: &Target,
    start: Instant,
    measured: &mut Measurement,
) -> Result<End, String> {
    let request = Request::builder()
        .method(Method::GET)
        .uri(target.uri.clone())
        .body(())
        .map_err(|error| format!("create request: {error}", error = Chain(&error)))?;
    let mut response = client
        .send(request.map(|()| http_body_util::Empty::<bytes::Bytes>::new()))
        .await
        .map_err(|error| Chain(&error).to_string())?;
    measured.headers = Some((start.elapsed(), response.head.status));
    while let Some(chunk) = response
        .body
        .next()
        .await
        .map_err(|error| format!("read response: {}", Chain(&error)))?
    {
        if measured.truncated(chunk.len()) {
            return Ok(End::Truncated);
        }
    }
    Ok(End::Complete)
}

async fn http1_exchange(
    client: &reqwest::Client,
    target: &url::Url,
    start: Instant,
    measured: &mut Measurement,
) -> Result<End, String> {
    let mut response = client
        .get(target.clone())
        .send()
        .await
        .map_err(|error| Chain(&error).to_string())?;
    measured.headers = Some((start.elapsed(), response.status()));
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("read response: {}", Chain(&error)))?
    {
        if measured.truncated(chunk.len()) {
            return Ok(End::Truncated);
        }
    }
    Ok(End::Complete)
}
