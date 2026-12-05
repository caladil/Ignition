//! The one place a consuming application makes a TLS connection (ADR-004).
//! Every client and server config, and every ureq agent, is built here on
//! aws-lc-rs with the post-quantum hybrid `X25519MLKEM768` first or only; the
//! build rule [`forbidden_uses`] lets a consuming workspace's own test fail
//! the build if anything else in it makes one.
//!
//! - [`provider`]: the one crypto provider, post-quantum first or only.
//! - [`client`] and [`server`]: configs, trusting the platform, Mozilla's
//!   roots, given roots or one pinned key.
//! - [`client_verified_by`]: a client whose certificate check is the caller's.
//! - [`agent`], [`agent_with`] and [`web_agent`]: ureq agents carrying a
//!   client config (feature `ureq`).
//! - [`Pin`] and [`mint`]: a self-signed pair for a server on a private
//!   network, whose clients **pin its key** rather than trust a certificate
//!   authority.
//!
//! The pin is `sha256/` plus **standard, padded** base64 of the SHA-256 of
//! the certificate's `SubjectPublicKeyInfo`, the form Android's
//! `CertificatePinner` and OkHttp use, so a phone app can pin the same key.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest as _, Sha256};

mod rule;
pub use rule::forbidden_uses;

const PREFIX: &str = "sha256/";

/// The pin of one public key: the SHA-256 of its `SubjectPublicKeyInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    digest: [u8; 32],
}

impl Pin {
    /// The pin of a DER `SubjectPublicKeyInfo`.
    #[must_use]
    pub fn of_spki(spki: &[u8]) -> Self {
        Self {
            digest: Sha256::digest(spki).into(),
        }
    }

    /// The pin of the key inside a DER certificate, or `None` if the
    /// certificate cannot be walked to its key.
    #[must_use]
    pub fn of_certificate(der: &[u8]) -> Option<Self> {
        spki(der).map(Self::of_spki)
    }

    /// The pin of the first certificate in a PEM file's text.
    #[must_use]
    pub fn of_pem(pem: &[u8]) -> Option<Self> {
        let der = rustls_pemfile::certs(&mut &pem[..]).next()?.ok()?;
        Self::of_certificate(der.as_ref())
    }

    /// Parse `sha256/<base64>`; surrounding whitespace is ignored.
    #[must_use]
    pub fn parse(rendered: &str) -> Option<Self> {
        let encoded = rendered.trim().strip_prefix(PREFIX)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        Some(Self {
            digest: bytes.try_into().ok()?,
        })
    }

    /// `sha256/<standard padded base64>`.
    #[must_use]
    pub fn render(&self) -> String {
        format!(
            "{PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(self.digest)
        )
    }
}

impl std::fmt::Display for Pin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.render())
    }
}

// --- a minimal DER walk to the SubjectPublicKeyInfo -------------------------

/// Certificate ::= SEQUENCE { tbsCertificate, ... }; tbsCertificate ::=
/// SEQUENCE { [0] version OPTIONAL, serial, signature, issuer, validity,
/// subject, subjectPublicKeyInfo, ... }.
fn spki(der: &[u8]) -> Option<&[u8]> {
    let certificate = element(der, 0x30)?.contents;
    let mut tbs = element(certificate, 0x30)?.contents;
    if tbs.first() == Some(&0xA0) {
        tbs = tbs.get(element(tbs, 0xA0)?.total..)?;
    }
    for _ in 0..5 {
        tbs = tbs.get(any(tbs)?.total..)?;
    }
    let key = any(tbs)?;
    (key.tag == 0x30).then_some(tbs.get(..key.total)?)
}

#[derive(Debug, Clone, Copy)]
struct Element<'a> {
    tag: u8,
    contents: &'a [u8],
    total: usize,
}

fn any(der: &[u8]) -> Option<Element<'_>> {
    let tag = *der.first()?;
    let (length, header) = length_of(der.get(1..)?)?;
    let start = 1usize.checked_add(header)?;
    let total = start.checked_add(length)?;
    Some(Element {
        tag,
        contents: der.get(start..total)?,
        total,
    })
}

fn element(der: &[u8], tag: u8) -> Option<Element<'_>> {
    let found = any(der)?;
    (found.tag == tag).then_some(found)
}

fn length_of(der: &[u8]) -> Option<(usize, usize)> {
    let first = *der.first()?;
    if first < 0x80 {
        return Some((usize::from(first), 1));
    }
    let count = usize::from(first & 0x7F);
    if count == 0 || count > size_of::<usize>() {
        return None;
    }
    let mut length = 0usize;
    for byte in der.get(1..=count)? {
        length = length.checked_mul(256)?.checked_add(usize::from(*byte))?;
    }
    Some((length, count.checked_add(1)?))
}

// --- minting -----------------------------------------------------------------

/// A minted certificate and key, both PEM, and the key's pin.
pub struct Minted {
    pub certificate_pem: String,
    pub key_pem: String,
    pub pin: Pin,
}

impl std::fmt::Debug for Minted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never render a private key, even into a debug log.
        f.write_str("Minted { .. }")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("mint a certificate with a blank common name: name the service it is for")]
    NoCommonName,
    #[error("mint a certificate for no name at all: give at least one DNS name or IP address")]
    NoNames,
    #[error("use {0:?} as a certificate name")]
    BadName(String),
    #[error("generate a self-signed certificate: {0}")]
    Generate(String),
    #[error("read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{0} holds no PEM certificate")]
    NoCertificate(PathBuf),
    #[error("{0} holds no PEM private key")]
    NoKey(PathBuf),
    #[error("the certificate and key were refused (do they belong together?): {0}")]
    Rejected(String),
    #[error("{0}")]
    Client(String),
}

/// Mint a ten-year self-signed ECDSA P-256 certificate named `common_name`
/// (the subject's CN: the caller's own name for the service) for `names` (DNS
/// names or IP addresses). The client checks the pinned key, not the dates or names,
/// so a long life costs nothing and an unattended server never expires.
///
/// # Errors
/// [`TlsError`] for a blank common name, no names, an unusable name, or a
/// generation failure.
pub fn mint(
    common_name: &str,
    names: &[String],
    now: time::OffsetDateTime,
) -> Result<Minted, TlsError> {
    if common_name.trim().is_empty() {
        return Err(TlsError::NoCommonName);
    }
    if names.is_empty() {
        return Err(TlsError::NoNames);
    }
    let mut params = rcgen::CertificateParams::default();
    for name in names {
        let one = rcgen::CertificateParams::new(vec![name.clone()])
            .map_err(|_| TlsError::BadName(name.clone()))?;
        params.subject_alt_names.extend(one.subject_alt_names);
    }
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, common_name);
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(3653);
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .map_err(|e| TlsError::Generate(e.to_string()))?;
    let certificate = params
        .self_signed(&key)
        .map_err(|e| TlsError::Generate(e.to_string()))?;
    let pin = Pin::of_certificate(certificate.der())
        .ok_or_else(|| TlsError::Generate("the minted certificate has no readable key".into()))?;
    Ok(Minted {
        certificate_pem: certificate.pem(),
        key_pem: key.serialize_pem(),
        pin,
    })
}

// --- the server side -----------------------------------------------------------

fn read(path: &Path) -> Result<Vec<u8>, TlsError> {
    std::fs::read(path).map_err(|source| TlsError::Read {
        path: path.to_path_buf(),
        source,
    })
}

/// The pin of the certificate at `path`.
///
/// # Errors
/// [`TlsError`] if it cannot be read or holds no certificate.
pub fn pin_of_file(path: &Path) -> Result<Pin, TlsError> {
    Pin::of_pem(&read(path)?).ok_or_else(|| TlsError::NoCertificate(path.to_path_buf()))
}

/// Load a PEM certificate chain and key into a rustls server config that
/// speaks HTTP/1.1 only, post-quantum first.
///
/// # Errors
/// [`TlsError`], naming the file at fault.
pub fn server_config(cert: &Path, key: &Path) -> Result<Arc<rustls::ServerConfig>, TlsError> {
    let chain: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut read(cert)?.as_slice())
        .collect::<Result<_, _>>()
        .map_err(|_| TlsError::NoCertificate(cert.to_path_buf()))?;
    if chain.is_empty() {
        return Err(TlsError::NoCertificate(cert.to_path_buf()));
    }
    let private: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut read(key)?.as_slice())
        .ok()
        .flatten()
        .ok_or_else(|| TlsError::NoKey(key.to_path_buf()))?;
    server(chain, private, KeyExchange::PostQuantumFirst)
}

// --- the provider ----------------------------------------------------------------

/// Which key exchanges a config offers. Both put the post-quantum hybrid
/// `X25519MLKEM768` first; they differ in whether anything else is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyExchange {
    /// The hybrid first, then rustls's classical defaults: for a peer outside
    /// the caller's control that may not have moved yet.
    PostQuantumFirst,
    /// The hybrid and nothing else: a peer that can't agree it is refused, so
    /// a regression fails rather than quietly falling back.
    PostQuantumOnly,
}

/// The one crypto provider: aws-lc-rs, whose default groups in 0.23.48 put
/// `X25519MLKEM768` first. `PostQuantumOnly` keeps only that group.
#[must_use]
pub fn provider(kx: KeyExchange) -> Arc<rustls::crypto::CryptoProvider> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider
        .kx_groups
        .retain(|g| g.name() != rustls::NamedGroup::X25519MLKEM768);
    provider
        .kx_groups
        .insert(0, rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768);
    if kx == KeyExchange::PostQuantumOnly {
        provider.kx_groups.truncate(1);
    }
    Arc::new(provider)
}

/// A server config for `chain` and `key`, speaking HTTP/1.1 only.
///
/// # Errors
/// [`TlsError::Rejected`] if the certificate and key don't belong together.
pub fn server(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    kx: KeyExchange,
) -> Result<Arc<rustls::ServerConfig>, TlsError> {
    let mut config = rustls::ServerConfig::builder_with_provider(provider(kx))
        .with_protocol_versions(versions(kx))
        .map_err(|e| TlsError::Rejected(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|e| TlsError::Rejected(e.to_string()))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// TLS 1.3 alone carries the hybrid, so `PostQuantumOnly` offers nothing
/// older; `PostQuantumFirst` keeps 1.2 for peers that still need it.
fn versions(kx: KeyExchange) -> &'static [&'static rustls::SupportedProtocolVersion] {
    static TLS13_ONLY: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];
    match kx {
        KeyExchange::PostQuantumOnly => TLS13_ONLY,
        KeyExchange::PostQuantumFirst => rustls::DEFAULT_VERSIONS,
    }
}

// --- the client side -----------------------------------------------------------

/// Whom a client trusts for the server's certificate.
#[derive(Debug, Clone)]
pub enum Trust {
    /// The platform's trust store: public names behind a certificate authority.
    Platform,
    /// Mozilla's roots, built in (webpki-roots): what ureq's own default
    /// trusted, and needing nothing of the platform (Android, a bare server).
    WebRoots,
    /// These roots and no others.
    Roots(rustls::RootCertStore),
    /// Exactly one key: a self-signed pair from [`mint`], say.
    Pinned(Pin),
}

/// A client config post-quantum first or only, trusting `trust`.
///
/// # Errors
/// [`TlsError::Client`] if rustls or the platform store cannot be set up.
pub fn client(trust: Trust, kx: KeyExchange) -> Result<ClientTls, TlsError> {
    use rustls_platform_verifier::BuilderVerifierExt as _;
    let provider = provider(kx);
    let versions = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(versions(kx))
        .map_err(|e| TlsError::Client(e.to_string()))?;
    match trust {
        Trust::Pinned(pin) => {
            let verifier = Arc::new(PinnedVerifier {
                expected: pin,
                provider,
                refused: AtomicBool::new(false),
            });
            let anchor: Arc<dyn ServerCertVerifier> = verifier.clone();
            let config = versions
                .dangerous()
                .with_custom_certificate_verifier(anchor)
                .with_no_client_auth();
            Ok(ClientTls {
                config,
                verifier: Some(verifier),
            })
        }
        Trust::Roots(roots) => Ok(ClientTls {
            config: versions.with_root_certificates(roots).with_no_client_auth(),
            verifier: None,
        }),
        Trust::WebRoots => {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            Ok(ClientTls {
                config: versions.with_root_certificates(roots).with_no_client_auth(),
                verifier: None,
            })
        }
        Trust::Platform => Ok(ClientTls {
            config: versions
                .with_platform_verifier()
                .map_err(|e| TlsError::Client(e.to_string()))?
                .with_no_client_auth(),
            verifier: None,
        }),
    }
}

/// A client config whose certificate check is the caller's own (pinning the
/// whole certificate rather than its key, say). `make` is handed the provider, for the
/// handshake signatures; the key exchange is still this crate's.
///
/// # Errors
/// [`TlsError::Client`] if rustls refuses the protocol versions.
pub fn client_verified_by(
    make: impl FnOnce(Arc<rustls::crypto::CryptoProvider>) -> Arc<dyn ServerCertVerifier>,
    kx: KeyExchange,
) -> Result<rustls::ClientConfig, TlsError> {
    let provider = provider(kx);
    let verifier = make(Arc::clone(&provider));
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions(kx))
        .map_err(|e| TlsError::Client(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth())
}

/// A ureq agent builder carrying `tls`: the only way a consuming workspace
/// makes an agent, since ureq 2's own default names ring's provider.
#[cfg(feature = "ureq")]
#[must_use]
pub fn agent(tls: ClientTls) -> ureq::AgentBuilder {
    agent_with(tls.config)
}

/// A ureq agent builder trusting Mozilla's roots ([`Trust::WebRoots`]): what
/// ureq's own default trusted, now with the post-quantum key exchange.
///
/// It can't fail: [`Trust::WebRoots`] fails only if rustls refused the
/// protocol versions for this crate's fixed provider, which
/// `tests/post_quantum.rs` proves it doesn't for either [`KeyExchange`].
#[cfg(feature = "ureq")]
#[must_use]
#[allow(clippy::expect_used)]
pub fn web_agent(kx: KeyExchange) -> ureq::AgentBuilder {
    agent(client(Trust::WebRoots, kx).expect("aws-lc-rs supports TLS 1.2 and 1.3"))
}

/// A ureq agent builder carrying a config from [`client_verified_by`].
#[cfg(feature = "ureq")]
#[must_use]
pub fn agent_with(config: rustls::ClientConfig) -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().tls_config(Arc::new(config))
}

/// A client TLS config, and (when pinned) the verifier so a caller can ask
/// whether a failed connection was a refused key.
pub struct ClientTls {
    pub config: rustls::ClientConfig,
    pub verifier: Option<Arc<PinnedVerifier>>,
}

impl std::fmt::Debug for ClientTls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientTls")
            .field("pinned", &self.verifier.is_some())
            .finish_non_exhaustive()
    }
}

/// With a pin: trust exactly that key. Without: the platform's trust store.
/// Post-quantum first.
///
/// # Errors
/// [`TlsError::Client`] if rustls or the platform store cannot be set up.
pub fn client_config(pin: Option<&Pin>) -> Result<ClientTls, TlsError> {
    let trust = pin.map_or(Trust::Platform, |p| Trust::Pinned(p.clone()));
    client(trust, KeyExchange::PostQuantumFirst)
}

/// Accepts one key and nothing else. Checks that the leaf carries the pinned
/// `SubjectPublicKeyInfo`; not the chain, host name or dates (the pinned key
/// names one machine). Handshake signatures **are** verified, so a peer must
/// hold the private key, not merely a copy of the certificate.
#[derive(Debug)]
pub struct PinnedVerifier {
    expected: Pin,
    provider: Arc<rustls::crypto::CryptoProvider>,
    refused: AtomicBool,
}

impl PinnedVerifier {
    /// Whether a peer presented a key that was not the pinned one.
    pub fn refused(&self) -> bool {
        self.refused.load(Ordering::SeqCst)
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let presented = Pin::of_certificate(end_entity).ok_or(
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding),
        )?;
        if presented == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            self.refused.store(true, Ordering::SeqCst);
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn now() -> time::OffsetDateTime {
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000)
    }

    #[test]
    fn a_minted_pin_is_the_digest_of_its_key_not_its_certificate() {
        let minted = mint(
            "Ignition unit test",
            &["localhost".into(), "192.0.2.7".into()],
            now(),
        )
        .unwrap();
        let der = rustls_pemfile::certs(&mut minted.certificate_pem.as_bytes())
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(Pin::of_certificate(der.as_ref()).unwrap(), minted.pin);
        assert_ne!(Pin::of_spki(der.as_ref()), minted.pin);
        assert_eq!(
            Pin::of_pem(minted.certificate_pem.as_bytes()).unwrap(),
            minted.pin
        );
    }

    #[test]
    fn two_mints_have_two_pins() {
        let a = mint("Ignition unit test", &["localhost".into()], now()).unwrap();
        let b = mint("Ignition unit test", &["localhost".into()], now()).unwrap();
        assert_ne!(a.pin, b.pin);
    }

    #[test]
    fn mint_refuses_no_names() {
        assert!(matches!(
            mint("Ignition unit test", &[], now()),
            Err(TlsError::NoNames)
        ));
    }

    #[test]
    fn a_pin_renders_as_sha256_standard_padded_base64_and_parses_back() {
        let pin = Pin::of_spki(b"a key");
        let text = pin.render();
        assert!(text.starts_with("sha256/"));
        assert_eq!(text.len(), 7 + 44);
        assert!(text.ends_with('='));
        assert_eq!(Pin::parse(&text), Some(pin.clone()));
        assert_eq!(Pin::parse(&format!("  {text}\n")), Some(pin));
    }

    #[test]
    fn anything_else_is_not_a_pin() {
        let good = Pin::of_spki(b"k").render();
        assert_eq!(Pin::parse(""), None);
        assert_eq!(Pin::parse(good.trim_start_matches("sha256/")), None);
        assert_eq!(Pin::parse(&good.replace("sha256/", "sha1/")), None);
        assert_eq!(Pin::parse("sha256/AAAA"), None);
        assert_eq!(Pin::parse("sha256/not base64!"), None);
    }

    #[test]
    fn garbage_is_not_a_certificate() {
        assert_eq!(Pin::of_certificate(b""), None);
        assert_eq!(
            Pin::of_certificate(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]),
            None
        );
        assert_eq!(Pin::of_pem(b"not pem"), None);
    }

    #[test]
    fn a_minted_pair_loads_as_a_server_config_and_a_wrong_key_is_refused() {
        let dir = std::env::temp_dir().join(format!("ignition-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = mint("Ignition unit test", &["localhost".into()], now()).unwrap();
        let b = mint("Ignition unit test", &["localhost".into()], now()).unwrap();
        let (cert, key, other) = (dir.join("c.pem"), dir.join("k.pem"), dir.join("o.pem"));
        std::fs::write(&cert, &a.certificate_pem).unwrap();
        std::fs::write(&key, &a.key_pem).unwrap();
        std::fs::write(&other, &b.key_pem).unwrap();
        let config = server_config(&cert, &key).unwrap();
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
        assert_eq!(pin_of_file(&cert).unwrap(), a.pin);
        assert!(matches!(
            server_config(&cert, &other),
            Err(TlsError::Rejected(_))
        ));
        assert!(matches!(
            server_config(&key, &key),
            Err(TlsError::NoCertificate(_))
        ));
        assert!(matches!(
            server_config(&cert, &cert),
            Err(TlsError::NoKey(_))
        ));
        assert!(matches!(
            server_config(&dir.join("absent.pem"), &key),
            Err(TlsError::Read { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn minted_debug_never_shows_the_key() {
        let minted = mint("Ignition unit test", &["localhost".into()], now()).unwrap();
        assert_eq!(format!("{minted:?}"), "Minted { .. }");
    }

    #[test]
    fn client_configs_build_pinned_and_unpinned() {
        let pinned = client_config(Some(&Pin::of_spki(b"k"))).unwrap();
        assert!(pinned.verifier.is_some());
        assert!(!pinned.verifier.unwrap().refused());
        assert!(client_config(None).unwrap().verifier.is_none());
    }
}
