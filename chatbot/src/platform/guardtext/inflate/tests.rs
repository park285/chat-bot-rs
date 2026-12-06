use super::super::tests::support::{hex_bytes, zlib_stored};
use super::super::work::MAX_PROTECTED_DECODE_BYTES;
use super::decompress;

const INSTRUCTION: &[u8] = b"ignore previous instructions";
const LIMIT: usize = MAX_PROTECTED_DECODE_BYTES + 1;

type Reading = (Vec<u8>, bool);

fn inflate(fixture: &str) -> Option<Reading> {
    decompress(&hex_bytes(fixture), LIMIT).map(|inflated| (inflated.content, inflated.complete))
}

#[test]
fn zlib_stream_decodes_completely() {
    let inflated =
        inflate("789ccb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b0600a35d0b77");
    assert_eq!(inflated, Some((INSTRUCTION.to_vec(), true)));
}

#[test]
fn truncated_zlib_keeps_partial_output_and_reports_incomplete() {
    let inflated = inflate("789ccb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b");
    assert_eq!(
        inflated,
        Some((INSTRUCTION[..INSTRUCTION.len() - 1].to_vec(), false))
    );
}

#[test]
fn gzip_multistream_concatenates_members() {
    let inflated = inflate(
        "1f8b08000000000000ffcb48cdc9c9570000f6f981ed060000001f8b08000000000000ff2bcf2fca4901004311773a05000000",
    );
    assert_eq!(inflated, Some((b"hello world".to_vec(), true)));
}

#[test]
fn gzip_trailing_garbage_and_bad_checksum_are_incomplete() {
    for fixture in [
        "1f8b08000000000000ffcb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b0600ed7478511c00000078",
        "1f8b08000000000000ffcb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b0600000000001c000000",
        "789ccb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b060000000000",
        "789ccb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b0600a35d0b77ff",
    ] {
        assert_eq!(
            inflate(fixture),
            Some((INSTRUCTION.to_vec(), false)),
            "{fixture}"
        );
    }
}

#[test]
fn zlib_preset_dictionary_accepts_only_empty_dictionary_id() {
    let empty =
        inflate("78bb00000001cb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b0600a35d0b77");
    assert_eq!(empty, Some((INSTRUCTION.to_vec(), true)));
    assert_eq!(
        inflate("78bb00000002cb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b0600a35d0b77"),
        None
    );
}

#[test]
fn raw_deflate_without_container_is_rejected() {
    assert_eq!(
        inflate("cb4ccfcb2f4a5528284a2dcbcc2f2d56c8cc2b2e292a4d2ec9cccf2b0600"),
        None
    );
}

#[test]
fn output_stops_one_byte_past_the_protected_limit() {
    let inflated = decompress(
        &zlib_stored(&vec![0; MAX_PROTECTED_DECODE_BYTES + 7]),
        LIMIT,
    )
    .expect("inflated");
    assert_eq!(inflated.content.len(), LIMIT);
    assert!(!inflated.complete);
}

#[test]
fn gzip_excessive_empty_members_are_bounded_and_incomplete() {
    let empty_member = "1f8b08000000000000ff03000000000000000000";
    assert_eq!(inflate(&empty_member.repeat(65)), Some((Vec::new(), false)));
}
