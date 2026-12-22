use super::is_public_ip;

fn public(address: &str) -> bool {
    is_public_ip(address.parse().expect("ip"))
}

#[test]
fn non_public_v4_and_mapped_addresses_are_rejected() {
    for address in [
        "0.0.0.0",
        "10.0.0.1",
        "100.64.0.1",
        "100.127.255.254",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.254",
        "192.0.0.1",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.1.1",
        "198.18.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "::ffff:169.254.169.254",
        "::ffff:100.64.0.1",
    ] {
        assert!(!public(address), "{address} should be rejected");
    }
}

#[test]
fn non_public_v6_addresses_are_rejected() {
    for address in [
        "::",
        "::1",
        "64:ff9b::a00:1",
        "64:ff9b:0:1::1",
        "64:ff9b:1::1",
        "100::1",
        "2001::1",
        "2001:1::1",
        "2001:2::1",
        "2001:10::1",
        "2001:100::1",
        "2001:1ff::1",
        "2001:db8::1",
        "fc00::1",
        "fd12:3456:789a::1",
        "fe80::1",
        "fec0::1",
        "ff02::1",
    ] {
        assert!(!public(address), "{address} should be rejected");
    }
}

#[test]
fn public_addresses_are_allowed() {
    for address in [
        "1.1.1.1",
        "8.8.8.8",
        "2001:200::1",
        "2606:4700:4700::1111",
        "::ffff:8.8.8.8",
    ] {
        assert!(public(address), "{address} should be allowed");
    }
}
