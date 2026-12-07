use std::collections::HashSet;

pub fn resolve_stored_model<'a>(values: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    values
        .into_iter()
        .map(str::trim)
        .find(|value| !value.is_empty())
}

pub fn normalize_string_set<S: AsRef<str>>(values: impl IntoIterator<Item = S>) -> HashSet<String> {
    values
        .into_iter()
        .filter_map(|value| {
            let trimmed = value.as_ref().trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        })
        .collect()
}
