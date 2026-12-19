use flate2::{Crc, Decompress, FlushDecompress, Status};

const GZIP_HEADER_STRING_MAX: usize = 512;
const GZIP_FLAG_HEADER_CRC: u8 = 1 << 1;
const GZIP_FLAG_EXTRA: u8 = 1 << 2;
const GZIP_FLAG_NAME: u8 = 1 << 3;
const GZIP_FLAG_COMMENT: u8 = 1 << 4;
const ADLER_MODULUS: u32 = 65_521;
const DECOMPRESS_CHUNK_BYTES: usize = 8192;
const MAX_GZIP_MEMBERS: usize = 64;

#[derive(Debug)]
struct Failure;

type Step<T = ()> = Result<T, Failure>;

pub(super) struct Inflated {
    pub content: Vec<u8>,
    pub complete: bool,
}

fn adler32(bytes: &[u8]) -> u32 {
    let (low, high) = bytes.iter().fold((1u32, 0u32), |(low, high), &byte| {
        let low = (low + u32::from(byte)) % ADLER_MODULUS;
        (low, (high + low) % ADLER_MODULUS)
    });
    high << 16 | low
}

struct Reader<'a> {
    input: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    const fn new(input: &'a [u8]) -> Self {
        Self { input, position: 0 }
    }

    const fn at_end(&self) -> bool {
        self.position == self.input.len()
    }

    fn remaining(&self) -> Step<&'a [u8]> {
        self.input.get(self.position..).ok_or(Failure)
    }

    fn advance(&mut self, count: usize) -> Step {
        let next = self.position.checked_add(count).ok_or(Failure)?;
        if next > self.input.len() {
            return Err(Failure);
        }
        self.position = next;
        Ok(())
    }

    fn take(&mut self, count: usize) -> Step<&'a [u8]> {
        let next = self.position.checked_add(count).ok_or(Failure)?;
        let slice = self.input.get(self.position..next).ok_or(Failure)?;
        self.position = next;
        Ok(slice)
    }

    fn byte(&mut self) -> Step<u8> {
        let &byte = self.input.get(self.position).ok_or(Failure)?;
        self.position += 1;
        Ok(byte)
    }
}

struct Scratch {
    decoder: Decompress,
    chunk: Vec<u8>,
}

fn inflate_member(
    reader: &mut Reader<'_>,
    output: &mut Vec<u8>,
    limit: usize,
    scratch: &mut Scratch,
) -> Step {
    let input = reader.remaining()?;
    scratch.decoder.reset(false);
    loop {
        let remaining_cap = limit.saturating_sub(output.len());
        if remaining_cap == 0 {
            return Err(Failure);
        }
        let before_in = scratch.decoder.total_in();
        let before_out = scratch.decoder.total_out();
        let in_offset = usize::try_from(before_in).map_err(|_| Failure)?;
        let slice = input.get(in_offset..).ok_or(Failure)?;
        let cap = scratch.chunk.len().min(remaining_cap);
        let status = scratch
            .decoder
            .decompress(slice, &mut scratch.chunk[..cap], FlushDecompress::None)
            .map_err(|_| Failure)?;
        let produced =
            usize::try_from(scratch.decoder.total_out() - before_out).map_err(|_| Failure)?;
        output.extend_from_slice(&scratch.chunk[..produced]);
        match status {
            Status::StreamEnd => {
                let consumed = usize::try_from(scratch.decoder.total_in()).map_err(|_| Failure)?;
                reader.advance(consumed)?;
                return Ok(());
            }
            Status::Ok | Status::BufError => {
                if output.len() >= limit
                    || (scratch.decoder.total_in() == before_in && produced == 0)
                {
                    return Err(Failure);
                }
            }
        }
    }
}

fn zlib_header(reader: &mut Reader<'_>) -> Step {
    let header = reader.take(2)?;
    let (method, flags) = (header[0], header[1]);
    let check = u16::from_be_bytes([method, flags]);
    if method & 0x0f != 8 || method >> 4 > 7 || check % 31 != 0 {
        return Err(Failure);
    }
    if flags & 0x20 != 0 {
        let dictionary = reader.take(4)?;
        if u32::from_be_bytes([dictionary[0], dictionary[1], dictionary[2], dictionary[3]])
            != adler32(&[])
        {
            return Err(Failure);
        }
    }
    Ok(())
}

fn zlib_body(
    reader: &mut Reader<'_>,
    output: &mut Vec<u8>,
    limit: usize,
    scratch: &mut Scratch,
) -> Step {
    inflate_member(reader, output, limit, scratch)?;
    let trailer = reader.take(4)?;
    let checksum = u32::from_be_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    if checksum != adler32(output) || !reader.at_end() {
        return Err(Failure);
    }
    Ok(())
}

fn gzip_string(reader: &mut Reader<'_>, crc: &mut Crc) -> Step {
    for index in 0..GZIP_HEADER_STRING_MAX {
        let byte = reader.byte()?;
        if byte == 0 {
            let start = reader.position - index - 1;
            crc.update(&reader.input[start..reader.position]);
            return Ok(());
        }
    }
    Err(Failure)
}

fn gzip_header(reader: &mut Reader<'_>) -> Step {
    let fixed = reader.take(10)?;
    if fixed[..3] != [0x1f, 0x8b, 8] {
        return Err(Failure);
    }
    let flags = fixed[3];
    let mut crc = Crc::new();
    crc.update(fixed);
    if flags & GZIP_FLAG_EXTRA != 0 {
        let size = reader.take(2)?;
        crc.update(size);
        let length = usize::from(u16::from_le_bytes([size[0], size[1]]));
        crc.update(reader.take(length)?);
    }
    if flags & GZIP_FLAG_NAME != 0 {
        gzip_string(reader, &mut crc)?;
    }
    if flags & GZIP_FLAG_COMMENT != 0 {
        gzip_string(reader, &mut crc)?;
    }
    if flags & GZIP_FLAG_HEADER_CRC != 0 {
        let digest = reader.take(2)?;
        if digest[..] != crc.sum().to_le_bytes()[..2] {
            return Err(Failure);
        }
    }
    Ok(())
}

fn gzip_body(
    reader: &mut Reader<'_>,
    output: &mut Vec<u8>,
    limit: usize,
    scratch: &mut Scratch,
) -> Step {
    let mut members = 0_usize;
    loop {
        members += 1;
        if members > MAX_GZIP_MEMBERS {
            return Err(Failure);
        }
        let member_start = output.len();
        inflate_member(reader, output, limit, scratch)?;
        let trailer = reader.take(8)?;
        let digest = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
        let size = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
        let mut crc = Crc::new();
        crc.update(&output[member_start..]);
        if digest != crc.sum() || size != crc.amount() {
            return Err(Failure);
        }
        if reader.at_end() {
            return Ok(());
        }
        gzip_header(reader)?;
    }
}

type Body = fn(&mut Reader<'_>, &mut Vec<u8>, usize, &mut Scratch) -> Step;

pub(super) fn decompress(data: &[u8], limit: usize) -> Option<Inflated> {
    let mut reader = Reader::new(data);
    let body: Body = if zlib_header(&mut reader).is_ok() {
        zlib_body
    } else {
        reader = Reader::new(data);
        gzip_header(&mut reader).ok()?;
        gzip_body
    };
    let mut scratch = Scratch {
        decoder: Decompress::new(false),
        chunk: vec![0_u8; DECOMPRESS_CHUNK_BYTES],
    };
    let mut content = Vec::new();
    let complete = body(&mut reader, &mut content, limit, &mut scratch).is_ok();
    content.truncate(limit);
    Some(Inflated { content, complete })
}

#[cfg(test)]
mod tests;
