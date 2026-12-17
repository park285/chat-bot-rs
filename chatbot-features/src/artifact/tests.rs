mod csv;
mod html;
mod prepare;

use super::{Error, Format, Prepared, Request, prepare};

fn try_prepare(
    format: Format,
    file_name: &str,
    language: &str,
    content: &str,
) -> Result<Prepared, Error> {
    prepare(&Request {
        format,
        file_name,
        language,
        content,
    })
}

fn prepared(format: Format, file_name: &str, language: &str, content: &str) -> Prepared {
    match try_prepare(format, file_name, language, content) {
        Ok(prepared) => prepared,
        Err(error) => panic!("prepare {format} {file_name:?}: {error}"),
    }
}

fn content(prepared: &Prepared) -> String {
    String::from_utf8(prepared.content().to_vec()).unwrap_or_default()
}

fn html(source: &str) -> String {
    content(&prepared(Format::Html, "x.html", "", source))
}

fn html_body(source: &str) -> String {
    let document = html(source);
    let body = document.split_once("<body>").map_or("", |(_, body)| body);
    body.strip_suffix("</body></html>")
        .unwrap_or(body)
        .to_owned()
}

fn error_text(result: Result<Prepared, Error>) -> String {
    result.err().map_or_default(|error| error.to_string())
}
