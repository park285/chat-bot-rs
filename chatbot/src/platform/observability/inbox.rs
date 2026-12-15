use std::time::Duration;

use super::text::{self, Family};
use crate::platform::inbox_status::Diagnostics;

const TRANSITIONS: Family = Family::counter(
    "chat_bot_worker_inbox_transitions_total",
    "Durable webhook inbox storage transitions by bounded kind.",
);
const DEAD: Family = Family::counter(
    "chat_bot_worker_inbox_dead_total",
    "Durable webhook inbox dead-letter transitions by bounded reason.",
);
const LOCAL_DEPTH: Family = Family::gauge(
    "chat_bot_worker_inbox_local_buffer_depth",
    "Locally claimed webhook inbox items waiting for handler start, excluding running attempts. Not additive with the independently sampled shared eligible depth.",
);
const LOCAL_AGE: Family = Family::gauge(
    "chat_bot_worker_inbox_local_buffer_oldest_age_seconds",
    "Seconds since claim eligibility of the oldest locally buffered webhook inbox item, excluding running attempts.",
);
const DEAD_ROWS: Family = Family::gauge(
    "chat_bot_worker_inbox_dead_rows",
    "Current durable webhook inbox rows retained in the dead state.",
);
const UNRESOLVED: Family = Family::gauge(
    "chat_bot_worker_inbox_unresolved_dead_rows",
    "Current durable webhook inbox dead rows without an operational resolution.",
);
const RETRY_AGE: Family = Family::gauge(
    "chat_bot_worker_inbox_oldest_retry_age_seconds",
    "Seconds since admission (created_at) of the oldest durable webhook inbox row waiting in retry.",
);
const DEAD_AGE: Family = Family::gauge(
    "chat_bot_worker_inbox_oldest_dead_age_seconds",
    "Seconds since the terminal transition (completed_at) of the oldest retained durable webhook inbox dead row.",
);

pub(super) fn write(out: &mut String, diagnostics: &Diagnostics) {
    TRANSITIONS.header(out);
    for (transition, count) in diagnostics.transitions {
        let labels = text::labels(&[("transition", transition.as_str())]);
        text::sample(out, TRANSITIONS.name, &labels, &count.to_string());
    }
    DEAD.header(out);
    for (reason, count) in diagnostics.dead_reasons {
        let labels = text::labels(&[("reason", reason.as_str())]);
        text::sample(out, DEAD.name, &labels, &count.to_string());
    }
    let seconds = |age: Duration| crate::platform::numeric::format_g(age.as_secs_f64());
    for (family, value) in [
        (&LOCAL_DEPTH, diagnostics.local_buffered_depth.to_string()),
        (&LOCAL_AGE, seconds(diagnostics.oldest_local_buffered_age)),
        (&DEAD_ROWS, diagnostics.dead_rows.to_string()),
        (&UNRESOLVED, diagnostics.unresolved_dead_rows.to_string()),
        (&RETRY_AGE, seconds(diagnostics.oldest_retry_age)),
        (&DEAD_AGE, seconds(diagnostics.oldest_dead_age)),
    ] {
        text::gauge(out, family, &value);
    }
}
