use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use redis::{Client, ConnectionAddr, IntoConnectionInfo, RedisConnectionInfo, TlsCertificates};
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use url::{Host, ParseError, Url};
use zeroize::Zeroizing;

use crate::config;
use crate::platform::hostport;
use crate::platform::weburl::{self, Authority, Rejection};

pub const DEFAULT_PORT: u16 = 6379;
pub const MAX_CA_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Default)]
pub struct Settings<'a> {
    pub url: &'a str,
    pub username: &'a str,
    pub password: &'a str,
    pub tls_ca_file: Option<&'a Path>,
}

impl fmt::Debug for Settings<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Settings")
            .field("url_configured", &!self.url.is_empty())
            .field("username", &self.username)
            .field("password_configured", &!self.password.is_empty())
            .field("tls_ca_file", &self.tls_ca_file)
            .finish_non_exhaustive()
    }
}

impl<'a> From<&'a config::Valkey> for Settings<'a> {
    fn from(valkey: &'a config::Valkey) -> Self {
        Self {
            url: valkey.url.expose(),
            username: &valkey.username,
            password: valkey.password.expose(),
            tls_ca_file: valkey.tls_ca_file.as_deref(),
        }
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug)]
pub enum ConfigError {
    MissingUrl,
    IncompleteCredentials,
    InvalidUrl,
    UnsupportedEndpoint,
    InvalidAddress,
    InvalidDatabase,
    CredentialsInUrl,
    PasswordWithoutTls,
    CaFileWithoutTls,
    ReadCaFile(io::Error),
    CaFileTooLarge,
    NoCertificates,
    InvalidCertificate(BoxError),
    Client(BoxError),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid valkey connection configuration: ")?;
        let reason = match self {
            Self::ReadCaFile(_) => "read valkey CA file",
            Self::InvalidCertificate(_) => "valkey CA file is not usable",
            Self::Client(_) => "build valkey client",
            Self::MissingUrl => "VALKEY_URL is required",
            Self::IncompleteCredentials => {
                "VALKEY_USERNAME and VALKEY_PASSWORD_FILE must be configured together"
            }
            Self::InvalidUrl => "invalid valkey endpoint URL",
            Self::UnsupportedEndpoint => {
                "valkey endpoint must be a redis or rediss URL without query or fragment"
            }
            Self::InvalidAddress => "invalid valkey endpoint address",
            Self::InvalidDatabase => "invalid valkey database number",
            Self::CredentialsInUrl => {
                "valkey URL must not contain credentials; use username and password-file settings"
            }
            Self::PasswordWithoutTls => "authenticated Valkey TCP connections require TLS",
            Self::CaFileWithoutTls => "VALKEY_TLS_CA_FILE requires a rediss endpoint",
            Self::CaFileTooLarge => "valkey CA file exceeds 1 MiB",
            Self::NoCertificates => "valkey CA file contains no certificates",
        };
        formatter.write_str(reason)
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ReadCaFile(error) => Some(error),
            Self::InvalidCertificate(error) | Self::Client(error) => Some(&**error),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Trust {
    Native,
    Bundle(Vec<u8>),
}

#[derive(Clone, PartialEq, Eq)]
struct Credentials {
    username: String,
    password: Zeroizing<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    host: String,
    port: u16,
    database: i64,
    credentials: Option<Credentials>,
    trust: Option<Trust>,
}

impl fmt::Debug for Target {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Target")
            .field("endpoint", &self.endpoint())
            .field("database", &self.database)
            .field("tls", &self.uses_tls())
            .field("authenticated", &self.credentials.is_some())
            .finish_non_exhaustive()
    }
}

impl Target {
    pub fn parse(settings: &Settings<'_>) -> Result<Self, ConfigError> {
        let credentials = credentials(settings)?;
        let raw = settings.url.trim();
        let url = endpoint_url(raw)?;
        let secure = match url.scheme() {
            "redis" => false,
            "rediss" => true,
            _ => return Err(ConfigError::UnsupportedEndpoint),
        };
        let typed = Authority::of(raw)
            .filter(|typed| {
                !typed.host.is_empty() && url.query().is_none() && url.fragment().is_none()
            })
            .ok_or(ConfigError::UnsupportedEndpoint)?;
        let (host, port) = address(&url, typed)?;
        let database = database(url.path())?;
        if typed.userinfo.is_some() {
            return Err(ConfigError::CredentialsInUrl);
        }
        let trust = transport(settings, secure)?;
        let port = dial_port(&host, port)?;
        Ok(Self {
            host,
            port,
            database,
            credentials,
            trust,
        })
    }

    pub fn endpoint(&self) -> String {
        hostport::join(&self.host, self.port)
    }

    pub fn server_name(&self) -> Option<&str> {
        self.trust.as_ref().map(|_| self.host.as_str())
    }

    pub const fn database(&self) -> i64 {
        self.database
    }

    pub const fn uses_tls(&self) -> bool {
        self.trust.is_some()
    }

    pub const fn has_ca_bundle(&self) -> bool {
        matches!(self.trust, Some(Trust::Bundle(_)))
    }

    pub fn client(&self) -> Result<Client, ConfigError> {
        let addr = if self.uses_tls() {
            ConnectionAddr::TcpTls {
                host: self.host.clone(),
                port: self.port,
                insecure: false,
                tls_params: None,
            }
        } else {
            ConnectionAddr::Tcp(self.host.clone(), self.port)
        };
        let mut redis = RedisConnectionInfo::default().set_db(self.database);
        if let Some(credentials) = &self.credentials {
            redis = redis
                .set_username(&credentials.username)
                .set_password(&credentials.password);
        }
        let info = addr
            .into_connection_info()
            .map_err(|error| ConfigError::Client(Box::new(error)))?
            .set_redis_settings(redis);
        match &self.trust {
            Some(Trust::Bundle(pem)) => {
                let certificates = TlsCertificates {
                    client_tls: None,
                    root_cert: Some(pem.clone()),
                };
                Client::build_with_tls(info, certificates)
                    .map_err(|error| ConfigError::InvalidCertificate(Box::new(error)))
            }
            _ => Client::open(info).map_err(|error| ConfigError::Client(Box::new(error))),
        }
    }
}

fn credentials(settings: &Settings<'_>) -> Result<Option<Credentials>, ConfigError> {
    if settings.url.is_empty() {
        return Err(ConfigError::MissingUrl);
    }
    match (settings.username.is_empty(), settings.password.is_empty()) {
        (true, true) => Ok(None),
        (false, false) => Ok(Some(Credentials {
            username: settings.username.to_owned(),
            password: Zeroizing::new(settings.password.to_owned()),
        })),
        _ => Err(ConfigError::IncompleteCredentials),
    }
}

fn endpoint_url(raw: &str) -> Result<Url, ConfigError> {
    let Some(scheme) = weburl::scheme(raw) else {
        return Err(if weburl::relative_with_colon(raw) {
            ConfigError::InvalidUrl
        } else {
            ConfigError::UnsupportedEndpoint
        });
    };
    weburl::parse_strict(raw).map_err(|rejection| match rejection {
        Rejection::Parse(ParseError::InvalidPort)
            if Authority::of(raw).is_some_and(|typed| !typed.port_is_numeric()) =>
        {
            ConfigError::InvalidUrl
        }
        Rejection::Repairable if raw.contains(|character: char| character.is_ascii_control()) => {
            ConfigError::InvalidUrl
        }
        _ if !valkey_scheme(scheme) => ConfigError::UnsupportedEndpoint,
        Rejection::Parse(ParseError::InvalidPort | ParseError::EmptyHost) => {
            ConfigError::InvalidAddress
        }
        Rejection::Repairable
        | Rejection::InvalidEscape
        | Rejection::EncodedHost
        | Rejection::RewrittenHost
        | Rejection::DotSegment
        | Rejection::Parse(_) => ConfigError::InvalidUrl,
    })
}

const fn valkey_scheme(scheme: &str) -> bool {
    scheme.eq_ignore_ascii_case("redis") || scheme.eq_ignore_ascii_case("rediss")
}

type Address = (String, Option<u16>);

fn address(url: &Url, typed: Authority<'_>) -> Result<Address, ConfigError> {
    let host = match url.host() {
        Some(Host::Ipv6(_)) => typed.host.to_owned(),
        Some(Host::Domain(name)) if dialable_name(name) => name.to_owned(),
        _ => return Err(ConfigError::InvalidAddress),
    };
    let port = match typed.port {
        None => Some(DEFAULT_PORT),
        Some(_) => url.port(),
    };
    Ok((host, port))
}

fn dialable_name(name: &str) -> bool {
    match Host::parse(name) {
        Ok(Host::Domain(domain)) => domain.eq_ignore_ascii_case(name),
        Ok(Host::Ipv4(address)) => address.to_string() == name,
        Ok(Host::Ipv6(_)) | Err(_) => false,
    }
}

const fn dial_port(host: &str, port: Option<u16>) -> Result<u16, ConfigError> {
    match port {
        Some(port @ 1..) if !host.is_empty() => Ok(port),
        _ => Err(ConfigError::InvalidAddress),
    }
}

fn database(path: &str) -> Result<i64, ConfigError> {
    let path = path.strip_prefix('/').unwrap_or(path);
    if path.is_empty() {
        return Ok(0);
    }
    path.parse::<i64>()
        .ok()
        .filter(|database| *database >= 0)
        .ok_or(ConfigError::InvalidDatabase)
}

fn transport(settings: &Settings<'_>, secure: bool) -> Result<Option<Trust>, ConfigError> {
    if !secure {
        if !settings.password.is_empty() {
            return Err(ConfigError::PasswordWithoutTls);
        }
        if settings.tls_ca_file.is_some() {
            return Err(ConfigError::CaFileWithoutTls);
        }
        return Ok(None);
    }
    settings
        .tls_ca_file
        .map_or(Ok(Trust::Native), |path| {
            read_bundle(path).map(Trust::Bundle)
        })
        .map(Some)
}

fn read_bundle(path: &Path) -> Result<Vec<u8>, ConfigError> {
    let mut pem = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_CA_FILE_BYTES + 1).read_to_end(&mut pem))
        .map_err(ConfigError::ReadCaFile)?;
    if u64::try_from(pem.len()).unwrap_or(u64::MAX) > MAX_CA_FILE_BYTES {
        return Err(ConfigError::CaFileTooLarge);
    }
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(&pem) {
        let certificate =
            certificate.map_err(|error| ConfigError::InvalidCertificate(Box::new(error)))?;
        roots
            .add(certificate)
            .map_err(|error| ConfigError::InvalidCertificate(Box::new(error)))?;
    }
    if roots.is_empty() {
        return Err(ConfigError::NoCertificates);
    }
    Ok(pem)
}
