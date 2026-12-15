use super::{escape_key_part, query_escape};

#[test]
fn query_escape_encodes_reserved_and_control_bytes() {
    for (input, want) in [
        ("0", "0"),
        ("A", "A"),
        ("-", "-"),
        (".", "."),
        ("_", "_"),
        ("~", "~"),
        (" ", "+"),
        ("/", "%2F"),
        ("+", "%2B"),
        ("=", "%3D"),
        ("\0", "%00"),
        ("\n", "%0A"),
        ("고양이", "%EA%B3%A0%EC%96%91%EC%9D%B4"),
    ] {
        assert_eq!(query_escape(input), want, "{input:?}");
    }
}

#[test]
fn trimmed_keys_preserve_the_existing_encoding_without_delimiter_collisions() {
    let inputs = ["a:b", "a%3Ab", "a+b", "a b", "a/b", "a%2Fb", "{a}", "한 글"];
    let expected = [
        "a%3Ab",
        "a%253Ab",
        "a%2Bb",
        "a+b",
        "a%2Fb",
        "a%252Fb",
        "%7Ba%7D",
        "%ED%95%9C+%EA%B8%80",
    ];
    assert_eq!(inputs.map(escape_key_part), expected);
    assert_eq!(escape_key_part("　a:b  "), "a%3Ab");
}
