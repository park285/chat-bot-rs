use tiny_skia::{Color, Pixmap};

use crate::bot::emoticon::transcode::{JPEG, MAX_DIMENSION, PNG, header_size, smaller};

fn png(width: u32, height: u32, alpha: u8) -> Vec<u8> {
    let mut pixmap = Pixmap::new(width, height).expect("pixmap");
    let mut seed = 0x9E37_79B9_u32;
    for pixel in pixmap.pixels_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let [red, green, blue, _] = seed.to_le_bytes();
        let color = Color::from_rgba8(red / 4 + 96, green / 4 + 96, blue / 4 + 96, alpha);
        *pixel = color.premultiply().to_color_u8();
    }
    pixmap.encode_png().expect("encode png")
}

#[test]
fn opaque_pngs_become_jpegs_when_that_saves_a_tenth() {
    let original = png(256, 256, u8::MAX);
    let (content_type, data) = smaller(PNG, original.clone());
    assert_eq!(content_type, JPEG);
    assert!(data.starts_with(b"\xFF\xD8\xFF"));
    assert!(
        data.len() * 10 < original.len() * 9,
        "{} {}",
        data.len(),
        original.len()
    );
    let back = jpeg_size(&data);
    assert_eq!(back, (256, 256));
}

#[test]
fn translucent_corrupt_and_other_images_stay_as_they_are() {
    let translucent = png(64, 64, 200);
    assert_eq!(smaller(PNG, translucent.clone()), (PNG, translucent));
    let corrupt = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x10\0\0\0\x10garbage".to_vec();
    assert_eq!(smaller(PNG, corrupt.clone()), (PNG, corrupt));
    let opaque = png(64, 64, u8::MAX);
    assert_eq!(
        smaller("image/webp", opaque.clone()),
        ("image/webp", opaque)
    );
}

#[test]
fn images_beyond_the_size_bound_are_not_decoded() {
    assert_eq!(header_size(&png(64, 32, u8::MAX)), Some((64, 32)));
    let wide = png(MAX_DIMENSION + 1, 1, u8::MAX);
    assert_eq!(header_size(&wide), None);
    assert_eq!(smaller(PNG, wide.clone()), (PNG, wide));
    let mut large = png(1, 1, u8::MAX);
    large[16..24].copy_from_slice(&[0, 0, 16, 0, 0, 0, 16, 0]);
    assert_eq!(header_size(&large), None);
    assert_eq!(header_size(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), None);
}

#[test]
fn apng_images_are_not_transcoded_to_static_jpeg() {
    let base = png(256, 256, u8::MAX);
    let ihdr_end = 8 + 4 + 4 + 13 + 4;
    let actl: [u8; 20] = [
        0, 0, 0, 8, b'a', b'c', b'T', b'L', 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut apng = Vec::with_capacity(base.len() + actl.len());
    apng.extend_from_slice(&base[..ihdr_end]);
    apng.extend_from_slice(&actl);
    apng.extend_from_slice(&base[ihdr_end..]);
    assert_eq!(smaller(PNG, apng.clone()), (PNG, apng));
}

fn jpeg_size(data: &[u8]) -> (u16, u16) {
    let start = data
        .windows(2)
        .position(|marker| marker == [0xFF, 0xC0])
        .expect("baseline frame");
    let frame = &data[start + 5..start + 9];
    (
        u16::from_be_bytes([frame[2], frame[3]]),
        u16::from_be_bytes([frame[0], frame[1]]),
    )
}
