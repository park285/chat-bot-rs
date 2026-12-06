use ::logging::stats;

use super::text::{self, Family};

const STDOUT_DROPPED: Family = Family::counter(
    "iris_stack_logging_stdout_dropped_total",
    "Total stdout log copies dropped by admission or target write failures.",
);
const STDOUT_TRUNCATED: Family = Family::counter(
    "iris_stack_logging_stdout_truncated_total",
    "Total oversized stdout log copies successfully written as truncated JSON.",
);
const FILE_WRITE_FAILED: Family = Family::counter(
    "iris_stack_logging_file_write_failed_total",
    "Total file log writes that returned an error or short write.",
);
const FILE_DROPPED: Family = Family::counter(
    "iris_stack_logging_file_dropped_total",
    "Total file log writes dropped because the async file queue was full.",
);

pub(super) fn write(out: &mut String) {
    let stats = stats();
    text::counter(out, &STDOUT_DROPPED, stats.stdout_dropped);
    text::counter(out, &STDOUT_TRUNCATED, stats.stdout_truncated);
    text::counter(out, &FILE_WRITE_FAILED, stats.file_write_failed);
    text::counter(out, &FILE_DROPPED, stats.file_dropped);
}
