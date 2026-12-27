use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use chatbot_platform::digest::sha256_hex;
use tempfile::TempDir;

use crate::support::{Outcome, combined, script, temp_dir, write_file};

const LOCK: &str = r#"version = 4

[[package]]
name = "chat-bot"
version = "0.1.0"
dependencies = [
 "iris-client",
 "serde",
]

[[package]]
name = "iris-client"
version = "0.1.0"
source = "git+https://github.com/park285/iris-client-rs.git?rev=f0c3de2#f0c3de2"

[[package]]
name = "serde"
version = "1.0.229"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;

const PACKAGES: &str = r#"{"format":2,"packages":[{"name":"chat-bot","version":"0.1.0","source":"local","root":true,"dependencies":[1,2]},{"name":"iris-client","version":"0.1.0","source":"git"},{"name":"serde","version":"1.0.229","source":"crates.io","kind":"build"}]}"#;

const DEPENDENCY_SECTION: &str = ".dep-v0";
const LOCK_SECTION: &str = ".chatbotrs.cargo-lock";

struct Section {
    name: &'static str,
    data: Vec<u8>,
    declared_size: Option<u64>,
}

impl Section {
    fn new(name: &'static str, data: Vec<u8>) -> Self {
        Self {
            name,
            data,
            declared_size: None,
        }
    }
}

fn elf_header(table_offset: usize, count: usize) -> Vec<u8> {
    let mut header = vec![0x7f, b'E', b'L', b'F', 2, 1, 1];
    header.resize(16, 0);
    header.extend(3_u16.to_le_bytes());
    header.extend(62_u16.to_le_bytes());
    header.extend(1_u32.to_le_bytes());
    header.extend([0; 16]);
    header.extend((table_offset as u64).to_le_bytes());
    header.extend(0_u32.to_le_bytes());
    header.extend(64_u16.to_le_bytes());
    header.extend([0; 4]);
    header.extend(64_u16.to_le_bytes());
    let count = u16::try_from(count).expect("test ELF section count fits u16");
    header.extend(count.to_le_bytes());
    header.extend((count - 1).to_le_bytes());
    header
}

fn section_header(name: u32, offset: usize, size: u64) -> Vec<u8> {
    let mut header = Vec::with_capacity(64);
    header.extend(name.to_le_bytes());
    header.extend(1_u32.to_le_bytes());
    header.extend([0; 16]);
    header.extend((offset as u64).to_le_bytes());
    header.extend(size.to_le_bytes());
    header.resize(64, 0);
    header
}

fn elf(mut sections: Vec<Section>) -> Vec<u8> {
    let mut names = vec![0_u8];
    let mut table = vec![0_u8; 64];
    let mut body: Vec<u8> = Vec::new();
    sections.push(Section::new(".shstrtab", Vec::new()));
    let last = sections.len() - 1;
    let mut name_offsets = Vec::with_capacity(sections.len());
    for section in &sections {
        name_offsets.push(u32::try_from(names.len()).expect("test ELF name table fits u32"));
        names.extend(section.name.as_bytes());
        names.push(0);
    }
    sections[last].data.clone_from(&names);
    for (section, name) in sections.iter().zip(name_offsets) {
        let size = section.declared_size.unwrap_or(section.data.len() as u64);
        table.extend(section_header(name, 64 + body.len(), size));
        body.extend(&section.data);
    }
    let mut binary = elf_header(64 + body.len(), sections.len() + 1);
    binary.extend(body);
    binary.extend(table);
    binary
}

fn adler32(data: &[u8]) -> u32 {
    let (mut low, mut high) = (1_u32, 0_u32);
    for byte in data {
        low = (low + u32::from(*byte)) % 65521;
        high = (high + low) % 65521;
    }
    (high << 16) | low
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len()).expect("fixture fits one stored block");
    let mut stream = vec![0x78, 0x01, 0x01];
    stream.extend(length.to_le_bytes());
    stream.extend((!length).to_le_bytes());
    stream.extend(data);
    stream.extend(adler32(data).to_be_bytes());
    stream
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u32,
}

impl Bits {
    fn push(&mut self, value: u32, count: u32) {
        for bit in 0..count {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let last = self.bytes.len() - 1;
            self.bytes[last] |= (((value >> bit) & 1) as u8) << (self.used % 8);
            self.used += 1;
        }
    }

    fn push_code(&mut self, code: u32, count: u32) {
        for bit in (0..count).rev() {
            self.push((code >> bit) & 1, 1);
        }
    }
}

fn zlib_zero_bomb(repeats: usize) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.push(1, 1);
    bits.push(1, 2);
    bits.push_code(0x30, 8);
    for _ in 0..repeats {
        bits.push_code(0xc5, 8);
        bits.push_code(0, 5);
    }
    bits.push_code(0, 7);
    let mut stream = vec![0x78, 0x01];
    stream.extend(bits.bytes);
    stream.extend(0_u32.to_be_bytes());
    stream
}

struct Fixture {
    _dir: TempDir,
    binary: PathBuf,
    lock: PathBuf,
}

fn fixture(sections: Vec<Section>) -> Fixture {
    let dir = temp_dir();
    let binary = dir.path().join("chat-bot");
    let lock = dir.path().join("Cargo.lock");
    std::fs::write(&binary, elf(sections)).expect("write binary fixture");
    write_file(&lock, LOCK, 0o600);
    Fixture {
        _dir: dir,
        binary,
        lock,
    }
}

fn sections(packages: &str, lock_digest: &str) -> Vec<Section> {
    vec![
        Section::new(".text", vec![0xc3; 32]),
        Section::new(DEPENDENCY_SECTION, zlib_stored(packages.as_bytes())),
        Section::new(LOCK_SECTION, format!("{lock_digest}\n").into_bytes()),
    ]
}

fn verify<const N: usize>(binaries: [&Path; N], lock: &Path) -> Outcome {
    let mut command = Command::new("python3");
    command
        .arg("-I")
        .arg(script("scripts/lib/chatbotrs-binary-provenance.py"))
        .args(binaries)
        .arg(lock);
    combined(command)
}

fn lock_digest() -> String {
    sha256_hex(LOCK.as_bytes())
}

#[test]
fn accepts_binary_built_from_the_checkout_lock() {
    let fixture = fixture(sections(PACKAGES, &lock_digest()));
    let outcome = verify([&fixture.binary], &fixture.lock);
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(
        outcome.output.trim(),
        format!(
            "verified 3 embedded packages against Cargo.lock sha256 {}",
            lock_digest()
        )
    );
}

#[test]
fn rejects_a_second_binary_built_from_another_lock() {
    let first = fixture(sections(PACKAGES, &lock_digest()));
    let second = fixture(sections(PACKAGES, &"0".repeat(64)));
    let outcome = verify([&first.binary, &second.binary], &first.lock);
    assert_eq!(outcome.code(), Some(1), "{}", outcome.output);
    assert!(outcome.contains("binary was built from Cargo.lock sha256"));
}

#[test]
fn rejects_binaries_that_do_not_match_the_lock() {
    let digest = lock_digest();
    let cases = [
        (
            sections(PACKAGES, &"0".repeat(64)),
            "binary was built from Cargo.lock sha256",
        ),
        (
            sections(&PACKAGES.replace("1.0.229", "1.0.230"), &digest),
            "serde 1.0.230 (crates.io)",
        ),
        (
            sections(
                &PACKAGES.replace(r#""source":"git""#, r#""source":"crates.io""#),
                &digest,
            ),
            "iris-client 0.1.0 (crates.io)",
        ),
        (
            sections(&PACKAGES.replace(r#""root":true,"#, ""), &digest),
            "root package is []",
        ),
        (
            sections(&PACKAGES.replace("chat-bot", "chatbot-tools"), &digest),
            "root package is ['chatbot-tools']",
        ),
    ];
    for (sections, error) in cases {
        let fixture = fixture(sections);
        let outcome = verify([&fixture.binary], &fixture.lock);
        assert!(
            outcome.code() == Some(1) && outcome.contains(error),
            "want {error}: {}",
            outcome.output
        );
    }
}

#[test]
fn rejects_malformed_binaries() {
    let digest = lock_digest();
    let mut oversized = sections(PACKAGES, &digest);
    oversized[1].declared_size = Some(1 << 40);
    let mut garbage = sections(PACKAGES, &digest);
    garbage[1].data = b"not zlib".to_vec();
    let cases = [
        (
            vec![Section::new(LOCK_SECTION, digest.clone().into_bytes())],
            "has no .dep-v0 section",
        ),
        (oversized, "exceeds the 1048576-byte limit"),
        (garbage, "is not zlib data"),
    ];
    for (sections, error) in cases {
        let fixture = fixture(sections);
        let outcome = verify([&fixture.binary], &fixture.lock);
        assert!(
            outcome.code() == Some(1) && outcome.contains(error),
            "want {error}: {}",
            outcome.output
        );
    }
    let fixture = fixture(sections(PACKAGES, &digest));
    std::fs::write(&fixture.binary, b"#!/bin/sh\n").expect("overwrite fixture");
    let outcome = verify([&fixture.binary], &fixture.lock);
    assert!(
        outcome.code() == Some(1) && outcome.contains("not an ELF binary"),
        "{}",
        outcome.output
    );
}

#[test]
fn bounds_decompression_of_hostile_dependency_section() {
    let mut hostile = sections(PACKAGES, &lock_digest());
    hostile[1].data = zlib_zero_bomb(80_000);
    assert!(hostile[1].data.len() < 1 << 20);
    let fixture = fixture(hostile);
    let started = Instant::now();
    let outcome = verify([&fixture.binary], &fixture.lock);
    let elapsed = started.elapsed();
    assert!(
        outcome.code() == Some(1)
            && outcome.contains("dependency section exceeds 16777216 bytes or is truncated"),
        "{}",
        outcome.output
    );
    assert!(elapsed < Duration::from_secs(20), "took {elapsed:?}");
}
