use http::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use http::{Response, StatusCode};
use serde::Serialize;
use tokio_util::bytes::Bytes;

const JSON: &str = "application/json";

#[derive(Serialize)]
struct ErrorBody<'a> {
    status: &'static str,
    error: &'a str,
}

pub fn json(status: StatusCode, payload: &impl Serialize) -> Response<Bytes> {
    let body = serde_json::to_vec(payload).map_or_else(
        |error| {
            tracing::error!(
                error = &error as &(dyn std::error::Error + 'static),
                "admin_json_encode_failed"
            );
            Bytes::new()
        },
        Bytes::from,
    );
    let mut response = status_only(status);
    *response.body_mut() = body;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(JSON));
    response
}

pub fn error(status: StatusCode, message: &str) -> Response<Bytes> {
    json(
        status,
        &ErrorBody {
            status: "error",
            error: message,
        },
    )
}

pub fn status_only(status: StatusCode) -> Response<Bytes> {
    let mut response = Response::new(Bytes::new());
    *response.status_mut() = status;
    response
}

pub fn no_store(mut response: Response<Bytes>) -> Response<Bytes> {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
