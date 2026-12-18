use jpeg_encoder::{ColorType, Encoder};
use tiny_skia::Pixmap;

pub const PNG: &str = "image/png";
pub const JPEG: &str = "image/jpeg";
pub const QUALITY: u8 = 88;
pub const MAX_DIMENSION: u32 = 4096;
pub const MAX_PIXELS: u64 = 8 << 20;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

pub fn smaller(content_type: &'static str, data: Vec<u8>) -> (&'static str, Vec<u8>) {
    if content_type != PNG {
        return (content_type, data);
    }
    match opaque_jpeg(&data) {
        Some(jpeg) if saves_a_tenth(jpeg.len(), data.len()) => (JPEG, jpeg),
        _ => (content_type, data),
    }
}

const fn saves_a_tenth(encoded: usize, original: usize) -> bool {
    encoded.saturating_mul(10) < original.saturating_mul(9)
}

fn opaque_jpeg(png: &[u8]) -> Option<Vec<u8>> {
    header_size(png)?;
    if is_apng(png) {
        return None;
    }
    let pixmap = Pixmap::decode_png(png).ok()?;
    if pixmap.pixels().iter().any(|pixel| pixel.alpha() != u8::MAX) {
        return None;
    }
    let width = u16::try_from(pixmap.width()).ok()?;
    let height = u16::try_from(pixmap.height()).ok()?;
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, QUALITY)
        .encode(pixmap.data(), width, height, ColorType::Rgba)
        .ok()?;
    Some(jpeg)
}

pub fn header_size(png: &[u8]) -> Option<(u32, u32)> {
    let rest = png.strip_prefix(PNG_SIGNATURE)?;
    let (_, rest) = rest.split_first_chunk::<4>()?;
    let (tag, rest) = rest.split_first_chunk::<4>()?;
    let (width, rest) = rest.split_first_chunk::<4>()?;
    let (height, _) = rest.split_first_chunk::<4>()?;
    let (width, height) = (u32::from_be_bytes(*width), u32::from_be_bytes(*height));
    let within = (1..=MAX_DIMENSION).contains(&width)
        && (1..=MAX_DIMENSION).contains(&height)
        && u64::from(width) * u64::from(height) <= MAX_PIXELS;
    (tag == b"IHDR" && within).then_some((width, height))
}

fn is_apng(png: &[u8]) -> bool {
    let Some(mut rest) = png.strip_prefix(PNG_SIGNATURE) else {
        return false;
    };
    while let Some((len_bytes, after_len)) = rest.split_first_chunk::<4>() {
        let Some((tag, after_tag)) = after_len.split_first_chunk::<4>() else {
            return false;
        };
        if tag == b"acTL" {
            return true;
        }
        if tag == b"IDAT" || tag == b"IEND" {
            return false;
        }
        let chunk_len = usize::try_from(u32::from_be_bytes(*len_bytes)).unwrap_or(usize::MAX);
        let skip = chunk_len.saturating_add(4);
        let Some(next) = after_tag.get(skip..) else {
            return false;
        };
        rest = next;
    }
    false
}
