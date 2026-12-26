use std::time::{Duration, Instant};

use url::{Host, ParseError, Url};

use super::{
    Authority, EndpointError, Rejection, components_decodable, decoded_host, escapes_valid,
    http_endpoint, parse_strict, percent_decode, relative_with_colon, repairable, scheme,
};

const INPUT_BYTES: usize = 1 << 18;
const BUDGET: Duration = Duration::from_secs(20);

#[test]
fn scheme_accepts_only_scheme_names() {
    for (raw, want) in [
        ("https://x.example/", Some("https")),
        ("Redis+TLS.v2-x://h", Some("Redis+TLS.v2-x")),
        ("mailto:a@b.example", Some("mailto")),
        ("1http://x.example", None),
        ("://x.example", None),
        ("h ttps://x.example", None),
        ("x.example/path", None),
    ] {
        assert_eq!(scheme(raw), want, "{raw}");
    }
}

#[test]
fn relative_with_colon_inspects_only_the_first_segment() {
    for (raw, want) in [
        (":6379", true),
        ("h ttps://x.example", true),
        ("//x.example:443/a", false),
        ("# Guide: notes", false),
        ("dir/a:b", false),
        ("?q=a:b", false),
    ] {
        assert_eq!(relative_with_colon(raw), want, "{raw}");
    }
}

#[test]
fn authority_reads_the_typed_text_after_two_slashes() {
    let typed = |raw| Authority::of(raw).map(|found| (found.userinfo, found.host, found.port));
    assert_eq!(
        typed("https://viewer@Host.Example:8443/p?q#f"),
        Some((Some("viewer"), "Host.Example", Some("8443")))
    );
    assert_eq!(
        typed("https://a@b@c.example/"),
        Some((Some("a@b"), "c.example", None))
    );
    assert_eq!(
        typed("https://evil.example\\@good.example/"),
        Some((None, "evil.example", None))
    );
    assert_eq!(
        typed("redis://[::1]:6379/0"),
        Some((None, "::1", Some("6379")))
    );
    assert_eq!(typed("redis://h:"), Some((None, "h", Some(""))));
    assert_eq!(
        typed("https://x.example?q"),
        Some((None, "x.example", None))
    );
    assert_eq!(
        typed("https://자료.example:443#경로"),
        Some((None, "자료.example", Some("443")))
    );
}

#[test]
fn authority_needs_a_scheme_and_exactly_two_slashes() {
    for raw in [
        "https:/x.example",
        "https:///x.example",
        "https:\\\\x.example",
        "https:/\\x.example",
        "mailto:a@b.example",
        "1http://x.example",
    ] {
        assert_eq!(Authority::of(raw), None, "{raw}");
    }
}

#[test]
fn port_text_parsing_cases_hold() {
    for (raw, has_port, numeric) in [
        ("redis://h", false, true),
        ("redis://h:", false, true),
        ("redis://h:6379", true, true),
        ("redis://h:1:2", true, true),
        ("redis://h:x:1", true, true),
        ("redis://h:x", true, false),
        ("redis://h:+1", true, false),
    ] {
        let typed = Authority::of(raw).expect("authority");
        assert_eq!(
            (typed.has_port(), typed.port_is_numeric()),
            (has_port, numeric),
            "{raw}"
        );
    }
}

#[test]
fn repairable_flags_text_the_parser_would_rewrite() {
    for (raw, want) in [
        (" https://x.example/", true),
        ("https://x.example/ ", true),
        ("https://x.example/a\tb", true),
        ("https://x.example/a\nb", true),
        ("https://x.example/\u{7f}", true),
        ("https://x.example\\y", true),
        ("https://x.example/a b", false),
        ("https://x.example/검색", false),
    ] {
        assert_eq!(repairable(raw), want, "{raw:?}");
    }
}

#[test]
fn repairable_detects_controls_and_backslashes_across_utf8_blocks() {
    for offset in 0..32 {
        let prefix = format!("https://x.example/한글{}", "a".repeat(offset));
        for byte in 0..=127u8 {
            let raw = format!("{prefix}{}끝", char::from(byte));
            assert_eq!(
                repairable(&raw),
                byte.is_ascii_control() || byte == b'\\',
                "{raw:?}"
            );
        }
    }
}

#[test]
fn escapes_need_two_hex_digits() {
    for (text, want) in [
        ("%41%7e", true),
        ("a%2Fb", true),
        ("자료%20한글%2F끝", true),
        ("%41%4한", false),
        ("%%20", false),
        ("%40%", false),
        ("", true),
        ("100%", false),
        ("%4", false),
        ("%zz", false),
    ] {
        assert_eq!(escapes_valid(text), want, "{text}");
    }
    assert_eq!(percent_decode("%ED%95%9C"), Some(vec![0xED, 0x95, 0x9C]));
    assert_eq!(percent_decode("a%2fb"), Some(b"a/b".to_vec()));
    assert_eq!(percent_decode("%"), None);
    assert_eq!(percent_decode("%G0"), None);
}

#[test]
fn decoded_host_follows_percent_unescaping() {
    for (typed, want) in [
        ("%ED%95%9C%EA%B5%AD.kr", Some("한국.kr")),
        ("fe80::1%25eth0", Some("fe80::1%eth0")),
        ("plain.example", Some("plain.example")),
        ("ex%61mple.com", None),
        ("dn%2Ekakao.com", None),
        ("%zz.example", None),
        ("%FF.example", None),
    ] {
        assert_eq!(decoded_host(typed).as_deref(), want, "{typed}");
    }
}

#[test]
fn components_decodable_checks_userinfo_path_and_fragment() {
    for (raw, want) in [
        ("https://x.example/%41", true),
        ("https://x.example/?q=%zz", true),
        ("https://x.example/a%zz", false),
        ("https://x.example/#%zz", false),
        ("https://%zz@x.example/", false),
    ] {
        let url = Url::parse(raw).expect("parse");
        assert_eq!(components_decodable(&url), want, "{raw}");
    }
}

#[test]
fn parse_strict_rejects_what_parsing_would_repair() {
    for (raw, want) in [
        (" https://x.example/", Rejection::Repairable),
        ("https://x.example/a b", Rejection::Repairable),
        ("https://x.example\\@y.example/", Rejection::Repairable),
        ("https://x.example/%zz", Rejection::InvalidEscape),
        ("https://ex%61mple.com/", Rejection::EncodedHost),
        ("https://%31%32%37.0.0.1/", Rejection::EncodedHost),
        (
            "https://[fe80::1%25eth0]/",
            Rejection::Parse(ParseError::InvalidIpv6Address),
        ),
        (
            "https://x.example:65536/",
            Rejection::Parse(ParseError::InvalidPort),
        ),
    ] {
        assert_eq!(parse_strict(raw).err(), Some(want), "{raw}");
    }
    let parsed = parse_strict("https://x.example/ok").expect("plain URL");
    assert_eq!(parsed.host(), Some(Host::Domain("x.example")));
}

#[test]
fn http_endpoint_accepts_only_urls_dialed_as_written() {
    for (raw, want) in [
        ("https://api.example/v1", "https://api.example/v1"),
        (
            "HTTP://API.Example:8080/base",
            "http://api.example:8080/base",
        ),
        ("https://[::1]:8443/v1", "https://[::1]:8443/v1"),
        ("https://127.0.0.1/v1", "https://127.0.0.1/v1"),
        ("https://api.example./v1", "https://api.example./v1"),
    ] {
        let endpoint = http_endpoint(raw).unwrap_or_else(|error| panic!("{raw}: {error}"));
        assert_eq!(endpoint.as_str(), want, "{raw}");
    }
}

#[test]
fn http_endpoint_names_each_shape_defect() {
    for (raw, want) in [
        ("api.example/v1", EndpointError::NotHttp),
        ("ftp://api.example", EndpointError::NotHttp),
        ("https:/api.example", EndpointError::NotHttp),
        ("https:api.example", EndpointError::NotHttp),
        ("https://api.example/v1?x=1", EndpointError::QueryOrFragment),
        ("https://api.example/v1?", EndpointError::QueryOrFragment),
        ("https://api.example/v1#", EndpointError::QueryOrFragment),
        (
            "https://viewer@api.example/v1?x",
            EndpointError::QueryOrFragment,
        ),
        ("https://viewer@api.example/v1", EndpointError::Credentials),
        ("https://@api.example/v1", EndpointError::Credentials),
    ] {
        assert_eq!(http_endpoint(raw).err(), Some(want), "{raw}");
    }
}

#[test]
fn http_endpoint_refuses_text_the_parser_would_rewrite() {
    for (raw, want) in [
        ("https://", Rejection::Parse(ParseError::EmptyHost)),
        ("https://api.example\\@evil.example/", Rejection::Repairable),
        ("https://api.example/v1\n", Rejection::Repairable),
        ("https://ap%69.example/v1", Rejection::EncodedHost),
        ("https://0x7f000001/v1", Rejection::RewrittenHost),
        ("https://127.1/v1", Rejection::RewrittenHost),
        ("https://ａｐｉ.example/v1", Rejection::RewrittenHost),
        ("https://한국.kr/v1", Rejection::RewrittenHost),
        ("https://a`b.example/v1", Rejection::RewrittenHost),
        ("https://evil.example&x/v1", Rejection::RewrittenHost),
    ] {
        assert_eq!(
            http_endpoint(raw).err(),
            Some(EndpointError::Rejected(want)),
            "{raw}"
        );
    }
}

#[test]
fn adversarial_inputs_stay_within_budget() {
    let inputs = [
        format!("https://{}/", "1.".repeat(INPUT_BYTES / 2)),
        format!("https://{}x.example/", "@".repeat(INPUT_BYTES)),
        format!("https://x.example/{}", "%41".repeat(INPUT_BYTES / 3)),
        format!("https://xn--{}.example/", "a".repeat(INPUT_BYTES)),
        format!("redis://[{}]", "1:".repeat(INPUT_BYTES / 2)),
        format!("https://{}.example/", "ｘ".repeat(INPUT_BYTES / 3)),
        "%".repeat(INPUT_BYTES),
    ];
    let started = Instant::now();
    let outcomes: Vec<_> = inputs
        .iter()
        .map(|raw| {
            (
                parse_strict(raw).is_ok(),
                http_endpoint(raw).is_ok(),
                Authority::of(raw).is_some(),
                percent_decode(raw).is_some(),
                escapes_valid(raw),
            )
        })
        .collect();
    let elapsed = started.elapsed();
    assert!(elapsed < BUDGET, "{elapsed:?}");
    assert_eq!(
        outcomes,
        [
            (false, false, true, true, true),
            (true, false, true, true, true),
            (true, true, true, true, true),
            (false, false, true, true, true),
            (false, false, true, true, true),
            (true, false, true, true, true),
            (false, false, false, false, false),
        ]
    );
}
