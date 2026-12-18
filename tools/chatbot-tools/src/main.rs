mod checksql;
mod control_smoke;
mod flags;
mod h3;
mod loadtest;
mod profile_media_smoke;
mod webhook_smoke;
mod wire;

#[cfg(test)]
mod tests;

use chatbot_platform::errorchain::Chain;

use std::fs::File;
use std::future::Future;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

const COMMANDS: &str = "check-sql, http3-control-smoke, http3-webhook-smoke, iris-profile-media-smoke, http3-loadtest, wire";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        return usage_exit();
    };
    match command.as_str() {
        "check-sql" => checksql::main(rest),
        "http3-control-smoke" => control_smoke::main(rest),
        "http3-webhook-smoke" => webhook_smoke::main(rest),
        "iris-profile-media-smoke" => profile_media_smoke::main(rest),
        "http3-loadtest" => loadtest::main(rest),
        "wire" => wire::main(rest),
        _ => usage_exit(),
    }
}

fn usage_exit() -> ExitCode {
    eprintln!("usage: chatbot-tools <command> [flags]\ncommands: {COMMANDS}");
    ExitCode::from(2)
}

pub fn parse_flags<O: flags::Options>(args: &[String]) -> Result<flags::Parsed<O>, ExitCode> {
    flags::parse(args).map_err(|exit| match exit {
        flags::Exit::Help(text) => {
            eprint!("{text}");
            ExitCode::SUCCESS
        }
        flags::Exit::Usage(text) => {
            eprint!("{text}");
            ExitCode::from(2)
        }
    })
}

pub fn block_on<F: Future>(future: F) -> io::Result<F::Output> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map(|runtime| runtime.block_on(future))
}

pub fn finish(outcome: Result<(), String>) -> ExitCode {
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

pub fn read_bounded_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    read_bounded(File::open(path)?, limit)
}

pub fn read_bounded(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut data)?;
    if u64::try_from(data.len()).unwrap_or(u64::MAX) > limit {
        return Err(io::Error::other(format!("input exceeds {limit} bytes")));
    }
    Ok(data)
}

pub fn print_line(line: &str) -> Result<(), String> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(|error| format!("write stdout: {error}", error = Chain(&error)))
}
