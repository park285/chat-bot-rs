use super::{
    Grounding, GroundingStatus, MAX_SOURCE_TITLE_BYTES, MAX_SOURCES, normalize_sources,
    valid_source_url,
};
use crate::ai::Citation;

fn citation(title: &str, url: &str) -> Citation {
    Citation {
        title: title.to_owned(),
        url: url.to_owned(),
    }
}

#[test]
fn normalized_keeps_https_unique_bounded_sources() {
    let grounding = Grounding {
        brief: "  근거  ".to_owned(),
        search_requests: 2,
        sources: vec![
            citation("a", "https://a.example/1"),
            citation("dup", "HTTPS://a.example/1"),
            citation("http", "http://insecure.example"),
            citation("", "  https://b.example/2 "),
            citation("c", "https://c.example/3"),
            citation("d", "https://d.example/4"),
            citation("e", "https://e.example/5"),
        ],
    }
    .normalized();
    assert_eq!(grounding.brief, "근거");
    assert!(grounding.searched());
    let urls: Vec<&str> = grounding
        .sources
        .iter()
        .map(|source| source.url.as_str())
        .collect();
    assert_eq!(urls.len(), MAX_SOURCES);
    assert_eq!(
        urls,
        [
            "https://a.example/1",
            "https://b.example/2",
            "https://c.example/3",
            "https://d.example/4"
        ]
    );
    assert_eq!(grounding.sources[1].title, "b.example");
}

#[test]
fn empty_title_is_filled_from_a_later_duplicate() {
    let sources = normalize_sources(&[
        citation("", "https://www.a.example/1"),
        citation("B", "https://b.example/2"),
        citation("C", "https://c.example/3"),
        citation("D", "https://d.example/4"),
        citation(" \t ", "https://WWW.A.example/1"),
        citation("B later", "https://B.example/2"),
        citation("E", "https://e.example/5"),
        citation("  A  title ", "HTTPS://www.a.example/1"),
        citation("A again", "https://www.a.example/1"),
    ]);
    let want = vec![
        citation("A title", "https://www.a.example/1"),
        citation("B", "https://b.example/2"),
        citation("C", "https://c.example/3"),
        citation("D", "https://d.example/4"),
    ];
    assert_eq!(sources, want);
}

#[test]
fn titles_drop_controls_and_fall_back_to_the_host() {
    let long = "가".repeat(MAX_SOURCE_TITLE_BYTES / 3 + 1);
    let sources = normalize_sources(&[
        citation("bidi\u{202e}evil\u{7}x", "https://one.example/"),
        citation(&long, "https://WWW.Two.Example/"),
        citation("", "https://three.example/?q#%zz"),
    ]);
    let titles: Vec<&str> = sources.iter().map(|source| source.title.as_str()).collect();
    assert_eq!(titles, ["bidi evil x", "two.example", "Source"]);
}

#[test]
fn searched_requires_brief_and_requests() {
    let brief_only = Grounding {
        brief: "x".to_owned(),
        ..Grounding::default()
    };
    let requests_only = Grounding {
        search_requests: 1,
        ..Grounding::default()
    };
    assert!(!brief_only.searched());
    assert!(!requests_only.searched());
    assert_eq!(GroundingStatus::NoSearch.as_str(), "no_search");
}

#[test]
fn rejects_non_public_ip_literals() {
    for raw in [
        "https://10.0.0.1/private",
        "https://[fe80::1]/link-local",
        "https://[fe80::1%25eth0]/zoned-link-local",
        "https://[::ffff:10.0.0.1]/mapped-private",
        "https://100.64.0.1/cgnat",
        "https://192.0.2.1/documentation",
        "https://198.18.0.1/benchmark",
        "https://198.51.100.1/documentation",
        "https://203.0.113.1/documentation",
        "https://224.0.0.1/multicast",
        "https://240.0.0.1/reserved",
        "https://[2001:db8::1]/documentation",
        "https://[ff02::1]/multicast",
        "https://[fec0::1]/",
        "https://[64:ff9b::a00:1]/",
        "https://[2606:4700:4700::1111%25eth0]/zoned-global",
        "https://[fc00::1%25eth0]/zoned-unique-local",
        "https://[::ffff:8.8.8.8%25eth0]/zoned-mapped",
    ] {
        assert!(!valid_source_url(raw), "{raw}");
    }
    for raw in [
        "https://8.8.8.8/dns",
        "https://[2606:4700:4700::1111]/dns",
        "https://example.com/doc",
    ] {
        assert!(valid_source_url(raw), "{raw}");
    }
}

#[test]
fn requires_ascii_ldh_hostnames() {
    let label63 = "a".repeat(63);
    let hostname253 = format!("{}{}", format!("{label63}.").repeat(3), "b".repeat(61));
    for raw in [
        "https://한국.kr/idn".to_owned(),
        "https://%ED%95%9C%EA%B5%AD.kr/percent-encoded-idn".to_owned(),
        "https://evil.com&x/sub-delim".to_owned(),
        "https://a<b>.com/angle".to_owned(),
        "https://a%25b.com/percent".to_owned(),
        "https://my_host.example/underscore".to_owned(),
        "https://-a.example/leading-hyphen".to_owned(),
        "https://a-.example/trailing-hyphen".to_owned(),
        "https://a..b/empty-label".to_owned(),
        format!("https://{label63}a.example/label-too-long"),
        format!("https://{hostname253}b/hostname-too-long"),
    ] {
        assert!(!valid_source_url(&raw), "{raw}");
    }
    for raw in [
        "https://xn--3e0b707e.kr/punycode".to_owned(),
        "https://EXAMPLE.com./upper-trailing-dot".to_owned(),
        format!("https://{label63}.example/label-limit"),
        format!("https://{hostname253}/hostname-limit"),
    ] {
        assert!(valid_source_url(&raw), "{raw}");
    }
}

#[test]
fn rejects_non_https_and_local_sources() {
    for raw in [
        "",
        "http://example.com/",
        "https://user@example.com/",
        "https://localhost/",
        "https://printer.local./",
        "https://example.com/a\tb",
        "https://example.com:443/%zz",
        "//example.com/",
    ] {
        assert!(!valid_source_url(raw), "{raw:?}");
    }
    assert!(valid_source_url("HTTPS://example.com:8443/a?b=%zz#c"));
}
