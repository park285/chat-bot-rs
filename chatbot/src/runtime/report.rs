use std::error::Error;
use std::fmt;
use std::io::Write;

use chatbot_platform::errorchain::Chain;
use logging::redact_diagnostic;
use serde::Serialize;
use time::OffsetDateTime;

use super::error::{StageError, fmt_notes};
use super::serve::Failure;
use crate::app::StartError;

pub(super) const RUN_FAILED: &str = "app_run_failed";
pub(super) const PROVIDER_CHECK_FAILED: &str = "ai_provider_check_failed";

#[derive(Serialize)]
struct Line<'a> {
    time: String,
    level: &'static str,
    msg: &'a str,
    error: &'a str,
}

pub(super) fn serve_failure(out: &mut dyn Write, failure: &Failure) {
    let diagnostic = fmt::from_fn(|f| match failure {
        Failure::Build(error) => {
            f.write_str("build app: ")?;
            build_chain(error, f)
        }
        Failure::Run(error) => error.fmt_causes(f, redact_cause),
    });
    write_line(
        out,
        &encode(
            OffsetDateTime::now_utc(),
            RUN_FAILED,
            &diagnostic.to_string(),
        ),
    );
}

fn build_chain(error: &(dyn Error + 'static), f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match error.downcast_ref::<StageError>() {
        Some(StageError::WithNote { failure, notes }) => fmt_notes(failure, notes, f, build_chain),
        Some(StageError::Wrap { stage, source }) => {
            write!(f, "{}: ", redact_diagnostic(stage))?;
            build_chain(source.as_ref(), f)
        }
        Some(StageError::Transparent(source)) => build_chain(source.as_ref(), f),
        Some(StageError::Leaf(_)) | None => {
            if let Some(start) = error.downcast_ref::<StartError>() {
                start.fmt_causes(f, redact_cause)
            } else {
                redact_cause(&Chain(error), f)
            }
        }
    }
}

fn redact_cause(cause: &dyn fmt::Display, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&redact_diagnostic(&cause.to_string()))
}

pub(super) fn stage(out: &mut dyn Write, stage: &str, error: &(dyn Error + 'static)) {
    stage_text(out, stage, &Chain(error).to_string());
}

pub(super) fn stage_text(out: &mut dyn Write, stage: &str, error: &str) {
    failure(out, RUN_FAILED, &format!("{stage}: {error}"));
}

pub(super) fn failure(out: &mut dyn Write, event: &str, error: &str) {
    write_line(out, &render(OffsetDateTime::now_utc(), event, error));
}

fn write_line(out: &mut dyn Write, line: &str) {
    let _ = out.write_all(line.as_bytes());
    let _ = out.flush();
}

pub(super) fn render(at: OffsetDateTime, event: &str, error: &str) -> String {
    encode(at, event, &redact_diagnostic(error))
}

fn encode(at: OffsetDateTime, event: &str, error: &str) -> String {
    let line = Line {
        time: timestamp(at),
        level: "ERROR",
        msg: event,
        error,
    };
    let encoded = serde_json::to_string(&line).unwrap_or_default();
    let mut text = encoded
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    text.push('\n');
    text
}

fn timestamp(at: OffsetDateTime) -> String {
    let fraction = format!(".{:03}", at.millisecond());
    let fraction = fraction.trim_end_matches('0').trim_end_matches('.');
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{fraction}Z",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}
