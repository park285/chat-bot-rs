use serde::Deserialize;

use super::{JsonObject, from_str};

#[derive(Deserialize)]
struct Quote {
    price: f64,
}

#[test]
fn json_numbers_parse_to_the_nearest_f64() {
    for text in [
        "0.0392766059081072e-7",
        "0.009394248339702732e-17",
        "0.15632850922312117107e17",
    ] {
        let JsonObject(quote) =
            from_str::<JsonObject<Quote>>(&format!("{{\"price\": {text}}}")).unwrap();
        let nearest: f64 = text.parse().unwrap();
        assert_eq!(quote.price.to_bits(), nearest.to_bits(), "{text}");
    }
}
