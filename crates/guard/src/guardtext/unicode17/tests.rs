use flate2::Crc;

use super::{Category, UNICODE_18_ASSIGNED_RANGES, category, is_unicode18_addition};

const UNICODE_17_PLANE_CRC32: [u32; 17] = [
    0x3c84_3228,
    0x9cb1_43ab,
    0x8bec_abe5,
    0x5eed_c904,
    0xb338_49f7,
    0xb338_49f7,
    0xb338_49f7,
    0xb338_49f7,
    0xb338_49f7,
    0xb338_49f7,
    0xb338_49f7,
    0xb338_49f7,
    0xb338_49f7,
    0xb338_49f7,
    0xe1c1_f2a0,
    0x1a1e_6ecd,
    0x1a1e_6ecd,
];

const fn code(category: Category) -> u8 {
    match category {
        Category::Letter => b'L',
        Category::NonspacingMark => b'n',
        Category::OtherMark => b'm',
        Category::Number => b'N',
        Category::Punctuation => b'P',
        Category::Symbol => b'S',
        Category::Separator => b'Z',
        Category::Control => b'c',
        Category::Format => b'f',
        Category::PrivateUse => b'o',
        Category::Surrogate => b's',
        Category::Unassigned => b'u',
    }
}

#[test]
fn every_scalar_keeps_its_unicode_17_category() {
    for (plane, want) in (0_u32..).zip(UNICODE_17_PLANE_CRC32) {
        let first = plane << 16;
        let codes: Vec<u8> = (first..=first | 0xFFFF)
            .filter_map(char::from_u32)
            .map(|value| code(category(value)))
            .collect();
        let mut crc = Crc::new();
        crc.update(&codes);
        assert_eq!(crc.sum(), want, "plane {plane}");
    }
}

#[test]
fn unicode_18_additions_are_sorted_disjoint_ranges_masked_at_both_ends() {
    for [(_, previous_end), (next_start, _)] in UNICODE_18_ASSIGNED_RANGES.array_windows() {
        assert!(
            previous_end + 1 < *next_start,
            "{previous_end:#x} {next_start:#x}"
        );
    }
    for (start, end) in UNICODE_18_ASSIGNED_RANGES {
        assert!(start <= end, "{start:#x}");
        for (code, masked) in [
            (start - 1, false),
            (start, true),
            (end, true),
            (end + 1, false),
        ] {
            let value = char::from_u32(code).expect("scalar");
            assert_eq!(is_unicode18_addition(value), masked, "{code:#x}");
        }
    }
}
