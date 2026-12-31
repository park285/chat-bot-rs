use std::assert_matches;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use base64ct::{Base64, Encoding};
use rustls::crypto::SupportedKxGroup;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{NamedGroup, ServerConfig, ServerConnection, StreamOwned};
use tokio_util::sync::CancellationToken;

use crate::{BootstrapError, Retry, Target, connect};
use chatbot_platform::valkey::Settings;

const PASSWORD: &str = "tls-fixture-password";
const ECDSA_SHA256: &[u8] = &[0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02];
const EC_PUBLIC_KEY: &[u8] = &[0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
const P256: &[u8] = &[0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
const COMMON_NAME: &[u8] = &[0x06, 0x03, 0x55, 0x04, 0x03];
const BASIC_CONSTRAINTS: &[u8] = &[0x06, 0x03, 0x55, 0x1D, 0x13];
const SUBJECT_ALT_NAME: &[u8] = &[0x06, 0x03, 0x55, 0x1D, 0x11];
const LOOPBACK: [u8; 4] = [127, 0, 0, 1];

fn tlv(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let mut encoded = vec![tag];
    let length = u16::try_from(body.len()).expect("test DER value fits two length bytes");
    let [high, low] = length.to_be_bytes();
    match length {
        0..0x80 => encoded.push(low),
        0x80..0x100 => encoded.extend([0x81, low]),
        _ => encoded.extend([0x82, high, low]),
    }
    encoded.extend(body);
    encoded
}

fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x30, parts)
}

fn name(common_name: &str) -> Vec<u8> {
    let attribute = sequence(&[COMMON_NAME, &tlv(0x0C, &[common_name.as_bytes()])]);
    sequence(&[&tlv(0x31, &[&attribute])])
}

fn extension(oid: &[u8], critical: bool, value: &[u8]) -> Vec<u8> {
    let flag = if critical {
        tlv(0x01, &[&[0xFF]])
    } else {
        Vec::new()
    };
    sequence(&[oid, &flag, &tlv(0x04, &[value])])
}

struct Key {
    pair: EcdsaKeyPair,
    pkcs8: Vec<u8>,
}

impl Key {
    fn generate() -> Self {
        let random = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random)
            .expect("generate P-256 key");
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref())
            .expect("load P-256 key");
        Self {
            pair,
            pkcs8: pkcs8.as_ref().to_vec(),
        }
    }

    fn public_key_info(&self) -> Vec<u8> {
        let algorithm = sequence(&[EC_PUBLIC_KEY, P256]);
        let point = tlv(0x03, &[&[0], self.pair.public_key().as_ref()]);
        sequence(&[&algorithm, &point])
    }
}

struct Subject<'a> {
    serial: u8,
    name: Vec<u8>,
    key: &'a Key,
    extension: Vec<u8>,
}

struct Authority {
    key: Key,
    name: Vec<u8>,
    certificate: Vec<u8>,
}

impl Authority {
    fn new() -> Self {
        let key = Key::generate();
        let name = name("valkey-tls-fixture-ca");
        let constraints = sequence(&[&tlv(0x01, &[&[0xFF]])]);
        let subject = Subject {
            serial: 1,
            name: name.clone(),
            key: &key,
            extension: extension(BASIC_CONSTRAINTS, true, &constraints),
        };
        let certificate = sign(&key, &name, &subject);
        Self {
            key,
            name,
            certificate,
        }
    }

    fn issue(&self, subject: &Subject<'_>) -> Vec<u8> {
        sign(&self.key, &self.name, subject)
    }

    fn pem(&self) -> String {
        let encoded = Base64::encode_string(&self.certificate);
        let lines: Vec<&str> = encoded
            .as_bytes()
            .chunks(64)
            .map(|chunk| std::str::from_utf8(chunk).expect("base64 is ASCII"))
            .collect();
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            lines.join("\n")
        )
    }
}

fn sign(issuer_key: &Key, issuer: &[u8], subject: &Subject<'_>) -> Vec<u8> {
    let algorithm = sequence(&[ECDSA_SHA256]);
    let validity = sequence(&[
        &tlv(0x17, &[b"200101000000Z"]),
        &tlv(0x17, &[b"491231235959Z"]),
    ]);
    let body = sequence(&[
        &tlv(0xA0, &[&tlv(0x02, &[&[2]])]),
        &tlv(0x02, &[&[subject.serial]]),
        &algorithm,
        issuer,
        &validity,
        &subject.name,
        &subject.key.public_key_info(),
        &tlv(0xA3, &[&sequence(&[&subject.extension])]),
    ]);
    let signature = issuer_key
        .pair
        .sign(&SystemRandom::new(), &body)
        .expect("sign certificate");
    sequence(&[&body, &algorithm, &tlv(0x03, &[&[0], signature.as_ref()])])
}

type Commands = Arc<Mutex<Vec<String>>>;

struct Server {
    port: u16,
    commands: Commands,
    key_exchange: Arc<Mutex<Option<NamedGroup>>>,
}

impl Server {
    fn start(authority: &Authority) -> Self {
        let key = Key::generate();
        let addresses = sequence(&[&tlv(0x87, &[&LOOPBACK])]);
        let leaf = authority.issue(&Subject {
            serial: 2,
            name: name("127.0.0.1"),
            key: &key,
            extension: extension(SUBJECT_ALT_NAME, false, &addresses),
        });
        let config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3 server")
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(leaf)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.pkcs8)),
        )
        .expect("server certificate");
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind TLS fixture");
        let port = listener.local_addr().expect("fixture address").port();
        let commands = Commands::default();
        let log = Arc::clone(&commands);
        let key_exchange: Arc<Mutex<Option<NamedGroup>>> = Arc::default();
        let negotiated = Arc::clone(&key_exchange);
        thread::spawn(move || serve(&listener, config, &log, &negotiated));
        Self {
            port,
            commands,
            key_exchange,
        }
    }

    fn key_exchange(&self) -> Option<NamedGroup> {
        *self
            .key_exchange
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn commands(&self) -> Vec<String> {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn serve(
    listener: &TcpListener,
    config: ServerConfig,
    commands: &Mutex<Vec<String>>,
    negotiated: &Mutex<Option<NamedGroup>>,
) {
    let Ok((mut stream, _)) = listener.accept() else {
        return;
    };
    let mut connection = ServerConnection::new(Arc::new(config)).expect("TLS session");
    if connection.complete_io(&mut stream).is_err() {
        return;
    }
    *negotiated.lock().unwrap_or_else(PoisonError::into_inner) = connection
        .negotiated_key_exchange_group()
        .map(SupportedKxGroup::name);
    respond(
        &mut BufReader::new(StreamOwned::new(connection, stream)),
        commands,
    );
}

fn respond<S: Read + Write>(stream: &mut BufReader<S>, commands: &Mutex<Vec<String>>) {
    while let Some(command) = read_command(stream) {
        let reply: &[u8] = if command == "PING" {
            b"+PONG\r\n"
        } else {
            b"+OK\r\n"
        };
        commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(command);
        if stream.get_mut().write_all(reply).is_err() {
            return;
        }
    }
}

fn read_length<R: BufRead>(reader: &mut R, marker: char) -> Option<usize> {
    let mut line = String::new();
    reader.read_line(&mut line).ok().filter(|read| *read > 0)?;
    line.trim_end().strip_prefix(marker)?.parse().ok()
}

fn read_command<R: BufRead>(reader: &mut R) -> Option<String> {
    let count = read_length(reader, '*')?;
    let mut words = Vec::with_capacity(count);
    for _ in 0..count {
        let length = read_length(reader, '$')?;
        let mut word = vec![0; length + 2];
        reader.read_exact(&mut word).ok()?;
        word.truncate(length);
        words.push(String::from_utf8(word).ok()?);
    }
    Some(words.join(" "))
}

fn single_attempt() -> Retry {
    Retry {
        budget: Duration::from_secs(10),
        interval: Duration::from_millis(100),
        max_attempts: NonZeroU32::MIN,
    }
}

#[tokio::test]
async fn authenticates_over_tls_trusted_through_the_ca_bundle() {
    let authority = Authority::new();
    let directory = tempfile::tempdir().expect("temp dir");
    let bundle = directory.path().join("ca.pem");
    std::fs::write(&bundle, authority.pem()).expect("write CA bundle");
    let server = Server::start(&authority);
    let url = format!("rediss://127.0.0.1:{}/2", server.port);
    let target = Target::parse(&Settings {
        url: &url,
        username: "default",
        password: PASSWORD,
        tls_ca_file: Some(&bundle),
    })
    .expect("TLS target with CA bundle");
    let valkey = connect(&target, single_attempt(), &CancellationToken::new())
        .await
        .expect("trusted TLS connection");
    valkey.ping().await.expect("PING over TLS");
    let commands = server.commands();
    assert_eq!(
        commands.first(),
        Some(&format!("AUTH default {PASSWORD}")),
        "{commands:?}"
    );
    assert!(commands.contains(&"SELECT 2".to_owned()), "{commands:?}");
    assert_eq!(
        commands.iter().filter(|command| *command == "PING").count(),
        2,
        "{commands:?}"
    );
    assert_eq!(server.key_exchange(), Some(NamedGroup::X25519MLKEM768));
}

#[tokio::test]
async fn untrusted_tls_fails_before_any_command_reaches_the_server() {
    let authority = Authority::new();
    let server = Server::start(&authority);
    let url = format!("rediss://127.0.0.1:{}", server.port);
    let target = Target::parse(&Settings {
        url: &url,
        username: "default",
        password: PASSWORD,
        tls_ca_file: None,
    })
    .expect("TLS target with native roots");
    let Err(error) = connect(&target, single_attempt(), &CancellationToken::new()).await else {
        panic!("a server certificate from an unknown issuer must be rejected");
    };
    assert_matches!(
        error,
        BootstrapError::Exhausted { attempts: 1, .. },
        "{error}"
    );
    assert_eq!(server.commands(), Vec::<String>::new());
}
