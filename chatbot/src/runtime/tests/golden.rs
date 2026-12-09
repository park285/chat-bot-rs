use http::StatusCode;
use time::OffsetDateTime;

use super::super::cli::{self, Mode};
use super::super::flags::{FlagSet, Rejection};
use super::super::probe::Report;
use super::super::report;
use super::super::resolve::{self, DECISIVE_IDS, IdError, parse_ids};

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn main_flag_set_parses_switches_help_and_rejects_bad_syntax() {
    let main = FlagSet {
        name: "chat-bot",
        specs: cli::FLAGS,
    };
    let parsed = main
        .parse(&owned(&[
            "--check-worker-profile=true",
            "-fresh-install=false",
        ]))
        .expect("parse switches");
    assert_eq!(
        Mode::from_flags(&parsed),
        Some(Mode::Check { providers: false })
    );
    assert_eq!(main.parse(&owned(&["-h"])), Err(Rejection::Help));
    assert_eq!(main.parse(&owned(&["--help"])), Err(Rejection::Help));
    assert_eq!(
        main.parse(&owned(&["--fresh-install=1"])),
        Err(Rejection::Invalid(
            "invalid boolean value \"1\" for --fresh-install".to_owned()
        ))
    );
    assert_eq!(
        main.parse(&owned(&["---bad"])),
        Err(Rejection::Invalid("invalid flag syntax: ---bad".to_owned()))
    );
    assert_eq!(
        main.parse(&owned(&["--=x"])),
        Err(Rejection::Invalid("invalid flag syntax: --=x".to_owned()))
    );
    assert_eq!(
        main.parse(&owned(&["--unknown"])),
        Err(Rejection::Invalid("unknown flag: --unknown".to_owned()))
    );
}

#[test]
fn resolve_flag_set_parses_text_values_and_rejects_missing_value() {
    let resolve_set = FlagSet {
        name: resolve::COMMAND,
        specs: resolve::FLAGS,
    };
    assert_eq!(
        resolve_set.parse(&owned(&["--ids"])),
        Err(Rejection::Invalid(
            "missing value for flag --ids".to_owned()
        ))
    );
    let parsed = resolve_set
        .parse(&owned(&["-ids=1,2", "--operator", "kapu", "--", "tail"]))
        .expect("parse resolve");
    assert_eq!(parsed.text("ids"), "1,2");
    assert_eq!(parsed.text("operator"), "kapu");
    assert_eq!(parsed.rest, ["tail"]);
}

#[test]
fn parse_ids_handles_empty_valid_overflow_and_capped_lists() {
    assert_eq!(parse_ids(""), Err(IdError::Missing));
    assert_eq!(parse_ids("1"), Ok(vec![1]));
    assert_eq!(parse_ids("1,2,-3,0"), Ok(vec![1, 2, -3, 0]));
    assert_eq!(
        parse_ids("1,2,3,4,5,6,7,8,9,10"),
        Ok((1..=i64::try_from(DECISIVE_IDS).expect("decisive")).collect())
    );
    for invalid in [
        "x",
        "1,",
        ",1",
        " 1",
        "9223372036854775808",
        "-9223372036854775809",
    ] {
        let error = parse_ids(invalid).expect_err(invalid);
        assert!(
            matches!(error, IdError::Invalid { .. }),
            "{invalid}: {error}"
        );
    }
}

#[test]
fn failure_report_renders_utc_json_line() {
    let at = OffsetDateTime::from_unix_timestamp_nanos(1_764_822_474_677_i128 * 1_000_000)
        .expect("timestamp");
    let line = report::render(at, "app_run_failed", "load \"config\"\nfailed");
    let parsed: serde_json::Value = serde_json::from_str(&line).expect("json line");
    assert!(line.ends_with('\n'));
    assert_eq!(parsed["time"], "2025-12-04T04:27:54.677Z");
    assert_eq!(parsed["level"], "ERROR");
    assert_eq!(parsed["msg"], "app_run_failed");
    assert_eq!(parsed["error"], "load \"config\"\nfailed");
}

#[test]
fn ready_probe_report_decodes_valid_and_rejects_malformed_payloads() {
    let body = br#"{"status":"ready","startedAt":"","uptimeSeconds":0,"dependencies":{"valkey":true,"stateDB":true,"iris":true},"runtime":{"metricsEnabled":true,"stackWorkerProfile":{"contractVersion":1,"profileId":"chatbotrs-test","profileHash":"abc"}}}"#;
    let decoded = Report::decode(StatusCode::OK, body).expect("valid report");
    let encoded: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&decoded).expect("encode")).expect("json");
    assert_eq!(encoded["httpStatus"], 200);
    assert_eq!(encoded["status"], "ready");
    assert_eq!(encoded["stackWorkerProfile"]["profileId"], "chatbotrs-test");

    let not_ready = Report::decode(StatusCode::SERVICE_UNAVAILABLE, body).expect("503 report");
    assert_eq!(not_ready.http_status, 503);

    let empty_obj = Report::decode(StatusCode::OK, b"{}").expect("empty object report");
    assert!(!empty_obj.ready());

    for invalid in [&b""[..], b"not-json", b"[]", b"123"] {
        assert!(
            Report::decode(StatusCode::OK, invalid).is_err(),
            "{}",
            String::from_utf8_lossy(invalid)
        );
    }
}
