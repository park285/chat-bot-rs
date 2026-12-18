use std::error::Error;
use std::fmt;

use super::Chain;

#[derive(Debug)]
struct Layer(&'static str, Option<Box<Self>>);

impl fmt::Display for Layer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl Error for Layer {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.1
            .as_deref()
            .map(|cause| cause as &(dyn Error + 'static))
    }
}

#[test]
fn chain_joins_every_layer_once() {
    let error = Layer(
        "send reply",
        Some(Box::new(Layer(
            "post /reply",
            Some(Box::new(Layer("connection refused", None))),
        ))),
    );
    assert_eq!(
        Chain(&error).to_string(),
        "send reply: post /reply: connection refused"
    );
    assert_eq!(Chain(&Layer("alone", None)).to_string(), "alone");
}
