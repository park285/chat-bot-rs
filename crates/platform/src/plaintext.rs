pub mod latex;

mod bidi;
mod fold;
mod links;
mod math;
mod name;
mod scan;
mod unicode;

#[cfg(test)]
mod tests;

pub use bidi::{is_bidi_control, strip_bidi_controls};
pub use fold::{fold_eq_ascii, lossy_string, lower};
pub use math::render_math_markdown;
pub use name::{MAX_DISPLAY_NAME_CHARS, MAX_DISPLAY_NAME_SCAN_BYTES, display_name};

pub fn render_plain_after_mention(input: &str, nickname: &str) -> String {
    let mention_line = format!("@{nickname}\n\n");
    match input.strip_prefix(mention_line.as_str()) {
        Some(body) => mention_line + &kakaoformat::render(body),
        None => kakaoformat::render(input),
    }
}
