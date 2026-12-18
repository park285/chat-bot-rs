mod annotations;
mod bounds;
mod commands;
mod environments;
mod expression;
mod fonts;
mod loose;
mod scripts;
mod symbols;
mod text;
mod value;

#[cfg(test)]
mod tests;

pub use bounds::environment_ends;
pub use expression::percent_is_literal;
pub use loose::{normalize_loose_display_math_blocks, transform_loose_inline_latex_parens};

use expression::parse_math;

const DELIMITERS: [(&str, &str); 4] = [("\\[", "\\]"), ("\\(", "\\)"), ("$$", "$$"), ("$", "$")];

pub fn render_latex(input: &str) -> String {
    let body = input.trim();
    if body.is_empty() {
        return input.to_owned();
    }
    strip_delimiters(body)
        .and_then(|body| parse_math(body, 0).ok())
        .map_or_else(|| input.to_owned(), |value| value.text)
}

fn strip_delimiters(body: &str) -> Option<&str> {
    let Some((open, close)) = DELIMITERS
        .into_iter()
        .find(|(open, _)| body.starts_with(open))
    else {
        return Some(body);
    };
    if body.len() < open.len() + close.len() {
        return None;
    }
    body.strip_prefix(open)?.strip_suffix(close)
}
