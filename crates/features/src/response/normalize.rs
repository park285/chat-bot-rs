pub(super) fn trim_in_place(text: &mut String) {
    text.truncate(text.trim_end().len());
    let leading = text.len() - text.trim_start().len();
    if leading > 0 {
        text.drain(..leading);
    }
}

pub(super) fn text(value: Option<String>) -> String {
    value.unwrap_or_default()
}
