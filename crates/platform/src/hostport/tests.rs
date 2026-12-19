use super::{InvalidHostPort, join, split};

#[test]
fn split_handles_brackets_and_empty_parts() {
    let accepted = [
        ("localhost:80", ("localhost", "80")),
        ("127.0.0.1:6379", ("127.0.0.1", "6379")),
        ("[::1]:80", ("::1", "80")),
        ("[fe80::1%lo0]:80", ("fe80::1%lo0", "80")),
        (":80", ("", "80")),
        ("host:", ("host", "")),
        ("[]:0", ("", "0")),
        ("[::1]:", ("::1", "")),
    ];
    for (input, want) in accepted {
        assert_eq!(split(input), Ok(want), "{input}");
    }
    for input in [
        "localhost",
        "[::1]",
        "[::1]x",
        "::1:80",
        "[::1]::80",
        "[::1",
        "[a]b]:80",
        "a[b:80",
        "a]b:80",
        "[a:b]c]:80",
        "",
    ] {
        assert_eq!(split(input), Err(InvalidHostPort), "{input}");
    }
}

#[test]
fn join_brackets_only_ipv6_literals() {
    assert_eq!(join("valkey", 6379), "valkey:6379");
    assert_eq!(join("::1", 6380), "[::1]:6380");
    assert_eq!(join("127.0.0.1", 1), "127.0.0.1:1");
}
