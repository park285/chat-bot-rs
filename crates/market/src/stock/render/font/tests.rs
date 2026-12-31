use super::{Face, MetadataProvider, fixed_to_pixels};

#[test]
fn fixed_point_becomes_the_nearest_pixel_with_ties_to_even() {
    let cases: [(i32, f32); 8] = [
        (0, 0.0),
        (96, 1.5),
        (-96, -1.5),
        (65_600, 1_025.0),
        (268_435_472, 4_194_304.0),
        (268_435_504, 4_194_305.0),
        (-268_435_504, -4_194_305.0),
        (i32::MIN, -33_554_432.0),
    ];
    for (value, expected) in cases {
        assert_eq!(
            fixed_to_pixels(value).to_bits(),
            expected.to_bits(),
            "{value}"
        );
    }
}

impl Face {
    pub(in super::super) fn covers(&self, character: char) -> bool {
        self.font.charmap().map(character).is_some()
    }
}
