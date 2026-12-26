use super::{fragment_unescapes, public_hostname};

#[test]
fn numeric_and_mapped_private_addresses_are_rejected() {
    for raw in [
        "https://0x7f000001/",
        "https://2130706433/",
        "https://0177.0.0.1/",
        "https://017700000001/",
        "https://127.1/",
        "https://127.000.000.001/",
        "https://0/",
        "https://0x7f.0.0.1/",
        "https://%31%32%37.0.0.1/",
        "https://[::ffff:127.0.0.1]/",
        "https://[::ffff:10.0.0.1]/",
        "https://[::1]/",
        "https://10.0.0.1/",
        "https://169.254.169.254/",
    ] {
        assert_eq!(public_hostname(raw), None, "{raw}");
    }
}

#[test]
fn rewritten_hosts_and_repaired_text_are_rejected() {
    for raw in [
        "https://ex%61mple.com/",
        "https://ｅｘａｍｐｌｅ.com/",
        "https://exa\u{ad}mple.com/",
        "https://evil.example\\@good.example/",
        "https://good.example\t/",
        "https://good.example/a\nb",
        " https://good.example/",
        "https://viewer@good.example/",
        "https://@good.example/",
        "https://good.example:443@other.example/",
        "https://good.example@other.example?x",
        "https://good.example:443@localhost/",
        "https:/good.example/",
        "https:good.example/",
        "https://good.example/a%zz",
        "https://xn--zz.example/",
        "https://example.123/",
        "https://LOCALHOST./",
        "https://nested.Example.LocalHost/",
        "https://nested.Example.Local./",
        "https://1.2.3.4.5/",
        "https://[fe80::1%25eth0]/",
        "https://good.example:65536/",
    ] {
        assert_eq!(public_hostname(raw), None, "{raw:?}");
    }
}

#[test]
fn public_hosts_keep_their_typed_spelling() {
    for (raw, want) in [
        ("https://Example.COM./a", "Example.COM."),
        ("https://Example.COM?x=@other.example", "Example.COM"),
        ("https://Example.COM", "Example.COM"),
        ("HTTPS://Example.COM:443/", "Example.COM"),
        ("https://8.8.8.8/dns", "8.8.8.8"),
        ("https://[2606:4700:4700::1111]/dns", "2606:4700:4700::1111"),
        ("https://[::ffff:8.8.8.8]/", "::ffff:8.8.8.8"),
        ("https://iris.example#fragment", "iris.example"),
        ("https://LOCAL./", "LOCAL."),
        ("https://local.example/", "local.example"),
        ("https://iris.example:8443/a?b=%zz", "iris.example"),
    ] {
        assert_eq!(public_hostname(raw), Some(want), "{raw}");
    }
}

#[test]
fn fragments_must_unescape() {
    for (raw, want) in [
        ("https://iris.example/#%41", true),
        ("https://iris.example/", true),
        ("https://iris.example/#%zz", false),
        ("https://iris.example/#a#%zz", false),
    ] {
        assert_eq!(fragment_unescapes(raw), want, "{raw}");
    }
}
