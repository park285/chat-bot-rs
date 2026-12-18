use super::{hex, log_ref, sha256_hex};

#[test]
fn sha256_hex_matches_published_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn hex_writes_two_lowercase_digits_per_byte() {
    assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
}

#[test]
fn log_ref_is_the_first_eight_digest_bytes_and_hides_the_input() {
    let composite = "bot:lock:draw:18446744073709551615:4611686018427387904:8691114094424718810";
    let reference = log_ref(composite);
    assert_eq!(reference, sha256_hex(composite.as_bytes())[..16]);
    assert_eq!(log_ref("abc"), "ba7816bf8f01cfea");
    for part in composite.split(':') {
        assert!(!reference.contains(part), "{part}");
    }
    assert_ne!(log_ref("bot:lock:ask:a:b"), log_ref("bot:lock:ask:a:c"));
}

#[test]
fn log_ref_passes_an_empty_value_through() {
    assert_eq!(log_ref(""), "");
}
