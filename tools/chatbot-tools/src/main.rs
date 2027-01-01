mod checksql;
mod console;
mod control_smoke;
mod flags;
mod h3;
mod input;
mod loadtest;
mod profile_media_smoke;
mod webhook_smoke;
mod wire;

#[cfg(test)]
mod tests;

pub use console::{finish, print_line};
pub use flags::parse_flags;
pub use input::{read_bounded, read_bounded_file};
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
