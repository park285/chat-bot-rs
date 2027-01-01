mod admin;
mod files;
mod fixture;
mod incumbent;
mod iris;
pub mod provider;
pub mod record;
mod state;

use crate::console::block_on;

use std::process::ExitCode;

const USAGE: &str =
    "expected iris, provider, bot-stop, state-sql PATH QUERY or http METHOD PATH BODY";

pub fn main(args: &[String]) -> ExitCode {
    let outcome = match args {
        [mode, method, path, body] if mode == "http" => {
            block_on(admin::request(method, path, body))
        }
        [mode, path, query] if mode == "state-sql" => block_on(state::query(path, query)),
        [mode] if mode == "iris" => block_on(iris::serve()),
        [mode] if mode == "provider" => block_on(provider::serve()),
        [mode] if mode == "bot-stop" => incumbent::stop_writer("bot"),
        _ => Err(USAGE.to_owned()),
    };
    crate::console::finish(outcome)
}
