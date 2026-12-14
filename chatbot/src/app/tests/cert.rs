use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use base64ct::{Base64, Encoding};

const ECDSA_WITH_SHA256: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const EC_PUBLIC_KEY: &[u8] = &[0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const PRIME256V1: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const COMMON_NAME: &[u8] = &[0x06, 0x03, 0x55, 0x04, 0x03];
const KEY_USAGE: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x0f];
const SUBJECT_ALT_NAME: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x11];
const BASIC_CONSTRAINTS: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x13];
const EXTENDED_KEY_USAGE: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x25];
const SERVER_AUTH: &[u8] = &[0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];
const VERSION_3: &[u8] = &[0xa0, 0x03, 0x02, 0x01, 0x02];
const SERIAL_CA: &[u8] = &[0x02, 0x01, 0x01];
const SERIAL_LEAF: &[u8] = &[0x02, 0x01, 0x02];
const CRITICAL_TRUE: &[u8] = &[0x01, 0x01, 0xff];
const CA_NAME: &[u8] = b"test-ca";
const HOST: &[u8] = b"localhost";

pub struct Identity {
    pub ca_file: PathBuf,
    pub ca_pem: String,
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

fn generate_key(random: &SystemRandom) -> (Vec<u8>, EcdsaKeyPair) {
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, random)
        .expect("generate key");
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref())
        .expect("parse key");
    (pkcs8.as_ref().to_vec(), key)
}

fn sign_certificate(tbs: &[u8], signer: &EcdsaKeyPair, random: &SystemRandom) -> Vec<u8> {
    let signature = signer.sign(random, tbs).expect("sign certificate");
    let algorithm = sequence(&[ECDSA_WITH_SHA256]);
    sequence(&[tbs, &algorithm, &bit_string(signature.as_ref())])
}

pub fn localhost(directory: &Path) -> Identity {
    let random = SystemRandom::new();
    let (_, ca_key) = generate_key(&random);
    let ca_tbs = ca_to_be_signed(ca_key.public_key().as_ref());
    let ca_der = sign_certificate(&ca_tbs, &ca_key, &random);

    let (leaf_pkcs8, leaf_key) = generate_key(&random);
    let leaf_tbs = leaf_to_be_signed(leaf_key.public_key().as_ref());
    let leaf_der = sign_certificate(&leaf_tbs, &ca_key, &random);

    let identity = Identity {
        ca_file: directory.join("ca.pem"),
        ca_pem: pem("CERTIFICATE", &ca_der),
        cert_file: directory.join("server.crt"),
        key_file: directory.join("server.key"),
    };
    std::fs::write(&identity.ca_file, &identity.ca_pem).expect("write CA");
    std::fs::write(&identity.cert_file, pem("CERTIFICATE", &leaf_der)).expect("write certificate");
    std::fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&identity.key_file)
        .expect("create PEM")
        .write_all(pem("PRIVATE KEY", &leaf_pkcs8).as_bytes())
        .expect("write PEM");
    identity
}

fn ca_to_be_signed(public_key: &[u8]) -> Vec<u8> {
    let name = common_name(CA_NAME);
    let basic = sequence(&[
        BASIC_CONSTRAINTS,
        CRITICAL_TRUE,
        &tlv(0x04, &sequence(&[CRITICAL_TRUE])),
    ]);
    let usage = sequence(&[
        KEY_USAGE,
        CRITICAL_TRUE,
        &tlv(0x04, &[0x03, 0x02, 0x02, 0x04]),
    ]);
    let extensions = tlv(0xa3, &sequence(&[&basic, &usage]));
    assemble_tbs(&Tbs {
        serial: SERIAL_CA,
        issuer: &name,
        subject: &name,
        public_key,
        extensions: &extensions,
    })
}

fn leaf_to_be_signed(public_key: &[u8]) -> Vec<u8> {
    let issuer = common_name(CA_NAME);
    let subject = common_name(HOST);
    let basic = sequence(&[BASIC_CONSTRAINTS, CRITICAL_TRUE, &tlv(0x04, &sequence(&[]))]);
    let usage = sequence(&[
        KEY_USAGE,
        CRITICAL_TRUE,
        &tlv(0x04, &[0x03, 0x02, 0x07, 0x80]),
    ]);
    let eku = sequence(&[EXTENDED_KEY_USAGE, &tlv(0x04, &sequence(&[SERVER_AUTH]))]);
    let san = sequence(&[SUBJECT_ALT_NAME, &tlv(0x04, &sequence(&[&tlv(0x82, HOST)]))]);
    let extensions = tlv(0xa3, &sequence(&[&basic, &usage, &eku, &san]));
    assemble_tbs(&Tbs {
        serial: SERIAL_LEAF,
        issuer: &issuer,
        subject: &subject,
        public_key,
        extensions: &extensions,
    })
}

fn common_name(value: &[u8]) -> Vec<u8> {
    sequence(&[&tlv(0x31, &sequence(&[COMMON_NAME, &tlv(0x0c, value)]))])
}

struct Tbs<'a> {
    serial: &'a [u8],
    issuer: &'a [u8],
    subject: &'a [u8],
    public_key: &'a [u8],
    extensions: &'a [u8],
}

fn assemble_tbs(fields: &Tbs<'_>) -> Vec<u8> {
    let validity = sequence(&[&tlv(0x17, b"200101000000Z"), &tlv(0x17, b"491231235959Z")]);
    let key_info = sequence(&[
        &sequence(&[EC_PUBLIC_KEY, PRIME256V1]),
        &bit_string(fields.public_key),
    ]);
    sequence(&[
        VERSION_3,
        fields.serial,
        &sequence(&[ECDSA_WITH_SHA256]),
        fields.issuer,
        &validity,
        fields.subject,
        &key_info,
        fields.extensions,
    ])
}

fn bit_string(bytes: &[u8]) -> Vec<u8> {
    tlv(0x03, &[&[0_u8][..], bytes].concat())
}

fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x30, &parts.concat())
}

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match u8::try_from(content.len()) {
        Ok(short) if short < 0x80 => out.push(short),
        _ => {
            let length = content.len().to_be_bytes();
            let skip = length.iter().take_while(|byte| **byte == 0).count();
            out.push(0x80 | u8::try_from(length.len() - skip).expect("length octets"));
            out.extend_from_slice(&length[skip..]);
        }
    }
    out.extend_from_slice(content);
    out
}

fn pem(label: &str, der: &[u8]) -> String {
    let encoded = Base64::encode_string(der);
    let lines: Vec<&str> = encoded
        .as_bytes()
        .chunks(64)
        .map(|chunk| std::str::from_utf8(chunk).expect("base64 is ASCII"))
        .collect();
    format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        lines.join("\n")
    )
}
