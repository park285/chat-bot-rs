mod conformance;

use std::process::ExitCode;

const USAGE: &str = "Usage: tossinvest-openapi-check\n  --spec <string>  path to an explicitly supplied official Toss OpenAPI JSON file\n";

enum Parsed {
    Spec(String),
    Exit(ExitCode),
}

fn parse(args: &[String]) -> Parsed {
    let mut spec = String::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--" || !arg.starts_with('-') || arg == "-" {
            break;
        }
        let name = arg.trim_start_matches('-');
        let (name, inline) = name
            .split_once('=')
            .map_or((name, None), |(name, value)| (name, Some(value)));
        match name {
            "h" | "help" => {
                eprint!("{USAGE}");
                return Parsed::Exit(ExitCode::SUCCESS);
            }
            "spec" => match inline.map(str::to_owned).or_else(|| rest.next().cloned()) {
                Some(value) => spec = value,
                None => return usage_error(&format!("missing value for flag --{name}")),
            },
            _ => return usage_error(&format!("unknown flag: --{name}")),
        }
    }
    Parsed::Spec(spec)
}

fn usage_error(message: &str) -> Parsed {
    eprint!("{message}\n{USAGE}");
    Parsed::Exit(ExitCode::from(2))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let spec = match parse(&args) {
        Parsed::Spec(spec) => spec,
        Parsed::Exit(code) => return code,
    };
    if spec.is_empty() {
        eprintln!("--spec is required");
        return ExitCode::from(2);
    }
    match conformance::check(std::path::Path::new(&spec)) {
        Ok(()) => {
            println!("Toss OpenAPI conformance: PASS");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Toss OpenAPI conformance: FAIL: {error}");
            ExitCode::FAILURE
        }
    }
}
