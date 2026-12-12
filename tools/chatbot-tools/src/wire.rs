mod admin;
mod fixture;
mod incumbent;
mod iris;
pub mod provider;
pub mod record;
mod state;

use chatbot::platform::errorchain::Chain;
use std::process::ExitCode;

const CERT_FILE: &str = "/work/cert.pem";
const CA_FILE: &str = "/work/ca.pem";
const KEY_FILE: &str = "/work/key.pem";
const USAGE: &str =
    "expected iris, provider, bot-stop, state-sql PATH QUERY or http METHOD PATH BODY";

pub fn main(args: &[String]) -> ExitCode {
    let outcome = match args {
        [mode, method, path, body] if mode == "http" => serve(admin::request(method, path, body)),
        [mode, path, query] if mode == "state-sql" => serve(state::query(path, query)),
        [mode] if mode == "iris" => serve(iris::serve()),
        [mode] if mode == "provider" => serve(provider::serve()),
        [mode] if mode == "bot-stop" => incumbent::stop_writer("bot"),
        _ => Err(USAGE.to_owned()),
    };
    crate::finish(outcome)
}

fn serve(future: impl Future<Output = Result<(), String>>) -> Result<(), String> {
    crate::block_on(future)
        .map_err(|error| format!("start runtime: {error}", error = Chain(&error)))?
}
