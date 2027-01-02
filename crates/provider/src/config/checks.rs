use std::time::Duration;

pub(super) fn failed(checks: &[(bool, &str)]) -> Vec<String> {
    checks
        .iter()
        .filter(|(ok, _)| !ok)
        .map(|(_, message)| (*message).to_owned())
        .collect()
}

pub(super) fn non_zero(durations: &[(&str, Duration)]) -> Vec<String> {
    durations
        .iter()
        .filter(|(_, value)| value.is_zero())
        .map(|(key, _)| format!("{key} must be > 0"))
        .collect()
}

pub(super) fn at_least_one(values: &[(&str, u64)]) -> Vec<String> {
    values
        .iter()
        .filter(|(_, value)| *value < 1)
        .map(|(key, _)| format!("{key} must be >= 1"))
        .collect()
}
