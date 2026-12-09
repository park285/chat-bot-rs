use super::{Exit, Flag, Nanos, Options, parse, usage};

#[derive(Debug, Default, PartialEq, Eq)]
struct Sample {
    url: String,
    count: i64,
    wait: Option<Nanos>,
}

impl Options for Sample {
    const NAME: &'static str = "sample";
    const FLAGS: &'static [Flag] = &[
        Flag {
            name: "url",
            kind: "string",
            default: "",
            usage: "target URL",
        },
        Flag {
            name: "count",
            kind: "int",
            default: "3",
            usage: "request count",
        },
        Flag {
            name: "wait",
            kind: "duration",
            default: "1s",
            usage: "pause",
        },
    ];

    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        match name {
            "url" => self.url = value.to_owned(),
            "count" => self.count = super::int(value)?,
            _ => self.wait = Some(super::duration(value)?),
        }
        Ok(())
    }
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn usage_failure(values: &[&str]) -> String {
    match parse::<Sample>(&args(values)) {
        Err(Exit::Usage(text)) => text.lines().next().unwrap_or_default().to_owned(),
        other => panic!("expected a usage error, got {other:?}"),
    }
}

#[test]
fn accepts_single_and_double_dash_with_inline_or_separate_values() {
    let (options, rest) = parse::<Sample>(&args(&[
        "-url",
        "https://h/x",
        "--count=7",
        "-wait",
        "1m30s",
        "tail",
    ]))
    .expect("parse");
    assert_eq!(
        options,
        Sample {
            url: "https://h/x".to_owned(),
            count: 7,
            wait: Some(Nanos(90_000_000_000))
        }
    );
    assert_eq!(rest, args(&["tail"]));
}

#[test]
fn stops_at_the_first_positional_or_double_dash() {
    let (options, rest) = parse::<Sample>(&args(&["--", "-url", "x"])).expect("parse");
    assert_eq!((options, rest), (Sample::default(), args(&["-url", "x"])));
    let (_, rest) = parse::<Sample>(&args(&["a", "-count", "2"])).expect("parse");
    assert_eq!(rest, args(&["a", "-count", "2"]));
}

#[test]
fn reports_flag_errors_with_usage() {
    assert_eq!(usage_failure(&["-nope"]), "unknown flag: --nope");
    assert_eq!(usage_failure(&["-count"]), "missing value for flag --count");
    assert_eq!(
        usage_failure(&["---count=1"]),
        "invalid flag syntax: ---count=1"
    );
    assert_eq!(
        usage_failure(&["-count", "abc"]),
        "invalid value \"abc\" for --count: parse error"
    );
    assert_eq!(
        usage_failure(&["-wait", "5"]),
        "invalid value \"5\" for --wait: parse error"
    );
}

#[test]
fn help_lists_flags_in_name_order() {
    assert_eq!(
        parse::<Sample>(&args(&["-h"])),
        Err(Exit::Help(usage::<Sample>()))
    );
    assert_eq!(
        usage::<Sample>(),
        "Usage: sample\n  --count <int>  request count (default 3)\n  --url <string>  target URL\n  --wait <duration>  pause (default 1s)\n"
    );
}

#[test]
fn only_positive_durations_become_timeouts() {
    assert_eq!(Nanos(0).positive(), None);
    assert_eq!(Nanos(-1).positive(), None);
    assert_eq!(
        Nanos(5).positive(),
        Some(std::time::Duration::from_nanos(5))
    );
}
