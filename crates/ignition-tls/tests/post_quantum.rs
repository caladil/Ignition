//! Post-quantum key exchange, proven by real handshakes on loopback
//! (ADR-004): every config `ignition-tls` makes agrees
//! `X25519MLKEM768`, a post-quantum-only side refuses a classical peer, and the
//! ureq adapter carries the same config into an HTTP request.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;

use ignition_tls::{KeyExchange, Minted, Trust, client, mint, provider, server};
use rustls::NamedGroup;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};

fn minted() -> Minted {
    let now = time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000);
    mint("Ignition handshake test", &["localhost".into()], now).unwrap()
}

fn chain_and_key(minted: &Minted) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
    let chain = rustls_pemfile::certs(&mut minted.certificate_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = rustls_pemfile::private_key(&mut minted.key_pem.as_bytes())
        .unwrap()
        .unwrap();
    (chain, key)
}

/// A server config offering only the classical X25519 group: a third party
/// that hasn't moved, or a downgrade.
fn classical_server(minted: &Minted) -> Arc<rustls::ServerConfig> {
    let (chain, key) = chain_and_key(minted);
    let mut classical = rustls::crypto::aws_lc_rs::default_provider();
    classical.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(classical))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    Arc::new(config)
}

/// A client config offering only X25519, pinned to `minted`.
fn classical_client(minted: &Minted) -> Arc<rustls::ClientConfig> {
    let mut classical = rustls::crypto::aws_lc_rs::default_provider();
    classical.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
    let mut roots = rustls::RootCertStore::empty();
    let (chain, _) = chain_and_key(minted);
    roots.add(chain[0].clone()).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(classical))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

/// Serve one connection: finish the handshake, answer one HTTP request, and
/// report the group agreed (or `None` if the handshake failed).
fn serve_once(config: Arc<rustls::ServerConfig>) -> (u16, mpsc::Receiver<Option<NamedGroup>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut conn = rustls::ServerConnection::new(config).unwrap();
        let mut group = None;
        while conn.is_handshaking() {
            if conn.complete_io(&mut sock).is_err() {
                let _ = tx.send(None);
                return;
            }
        }
        if let Some(g) = conn.negotiated_key_exchange_group() {
            group = Some(g.name());
        }
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        let mut buf = [0u8; 2048];
        let _ = tls.read(&mut buf);
        let _ =
            tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        let _ = tls.flush();
        conn.send_close_notify();
        let _ = conn.complete_io(&mut sock);
        let _ = tx.send(group);
    });
    (port, rx)
}

/// Connect with `config`, send one request, and say whether it worked and
/// which group the client saw.
fn connect(config: Arc<rustls::ClientConfig>, port: u16) -> Result<NamedGroup, String> {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let name = ServerName::try_from("localhost").unwrap();
    let mut conn = rustls::ClientConnection::new(config, name).unwrap();
    let mut tls = rustls::Stream::new(&mut conn, &mut sock);
    tls.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let _ = tls.read_to_end(&mut buf);
    conn.negotiated_key_exchange_group()
        .map(|g| g.name())
        .ok_or_else(|| "no group agreed".to_string())
}

fn pinned(minted: &Minted, kx: KeyExchange) -> Arc<rustls::ClientConfig> {
    Arc::new(
        client(Trust::Pinned(minted.pin.clone()), kx)
            .unwrap()
            .config,
    )
}

fn ours(minted: &Minted, kx: KeyExchange) -> Arc<rustls::ServerConfig> {
    let (chain, key) = chain_and_key(minted);
    server(chain, key, kx).unwrap()
}

// --- the provider -------------------------------------------------------------

#[test]
fn the_provider_offers_the_hybrid_first() {
    let first = provider(KeyExchange::PostQuantumFirst).kx_groups[0].name();
    assert_eq!(first, NamedGroup::X25519MLKEM768);
}

#[test]
fn post_quantum_only_offers_the_hybrid_and_nothing_else() {
    let groups: Vec<_> = provider(KeyExchange::PostQuantumOnly)
        .kx_groups
        .iter()
        .map(|g| g.name())
        .collect();
    assert_eq!(groups, vec![NamedGroup::X25519MLKEM768]);
}

#[test]
fn post_quantum_first_still_offers_classical_groups_after_it() {
    let groups: Vec<_> = provider(KeyExchange::PostQuantumFirst)
        .kx_groups
        .iter()
        .map(|g| g.name())
        .collect();
    assert!(groups.len() > 1);
    assert!(groups.contains(&NamedGroup::X25519));
}

// --- handshakes ---------------------------------------------------------------

#[test]
fn our_client_and_our_server_agree_the_hybrid() {
    for kx in [KeyExchange::PostQuantumFirst, KeyExchange::PostQuantumOnly] {
        let m = minted();
        let (port, seen) = serve_once(ours(&m, kx));
        assert_eq!(
            connect(pinned(&m, kx), port).unwrap(),
            NamedGroup::X25519MLKEM768
        );
        assert_eq!(seen.recv().unwrap(), Some(NamedGroup::X25519MLKEM768));
    }
}

#[test]
fn a_post_quantum_first_client_still_reaches_a_classical_server() {
    let m = minted();
    let (port, seen) = serve_once(classical_server(&m));
    assert_eq!(
        connect(pinned(&m, KeyExchange::PostQuantumFirst), port).unwrap(),
        NamedGroup::X25519
    );
    assert_eq!(seen.recv().unwrap(), Some(NamedGroup::X25519));
}

#[test]
fn a_post_quantum_only_client_refuses_a_classical_server() {
    let m = minted();
    let (port, seen) = serve_once(classical_server(&m));
    assert!(connect(pinned(&m, KeyExchange::PostQuantumOnly), port).is_err());
    assert_eq!(seen.recv().unwrap(), None);
}

#[test]
fn a_post_quantum_only_server_refuses_a_classical_client() {
    let m = minted();
    let (port, seen) = serve_once(ours(&m, KeyExchange::PostQuantumOnly));
    assert!(connect(classical_client(&m), port).is_err());
    assert_eq!(seen.recv().unwrap(), None);
}

#[test]
fn a_post_quantum_first_server_serves_a_classical_client() {
    let m = minted();
    let (port, seen) = serve_once(ours(&m, KeyExchange::PostQuantumFirst));
    assert_eq!(
        connect(classical_client(&m), port).unwrap(),
        NamedGroup::X25519
    );
    assert_eq!(seen.recv().unwrap(), Some(NamedGroup::X25519));
}

#[test]
fn a_pinned_client_still_refuses_another_key_over_the_hybrid() {
    let (m, other) = (minted(), minted());
    let (port, seen) = serve_once(ours(&other, KeyExchange::PostQuantumFirst));
    let tls = client(Trust::Pinned(m.pin.clone()), KeyExchange::PostQuantumFirst).unwrap();
    let verifier = tls.verifier.clone().unwrap();
    assert!(connect(Arc::new(tls.config), port).is_err());
    assert!(verifier.refused());
    assert_eq!(seen.recv().unwrap(), None);
}

#[test]
fn a_client_trusting_given_roots_agrees_the_hybrid() {
    let m = minted();
    let (chain, _) = chain_and_key(&m);
    let mut roots = rustls::RootCertStore::empty();
    roots.add(chain[0].clone()).unwrap();
    let tls = client(Trust::Roots(roots), KeyExchange::PostQuantumOnly).unwrap();
    let (port, seen) = serve_once(ours(&m, KeyExchange::PostQuantumOnly));
    assert_eq!(
        connect(Arc::new(tls.config), port).unwrap(),
        NamedGroup::X25519MLKEM768
    );
    assert_eq!(seen.recv().unwrap(), Some(NamedGroup::X25519MLKEM768));
}

#[test]
fn the_web_roots_build_for_both_kinds_and_refuse_a_self_signed_server() {
    for kx in [KeyExchange::PostQuantumFirst, KeyExchange::PostQuantumOnly] {
        let tls = client(Trust::WebRoots, kx).unwrap();
        assert!(tls.verifier.is_none());
        let m = minted();
        let (port, seen) = serve_once(ours(&m, kx));
        assert!(
            connect(Arc::new(tls.config), port).is_err(),
            "a self-signed key isn't under the web's roots"
        );
        assert_eq!(seen.recv().unwrap(), None);
    }
}

/// A caller's own verifier (pinning the whole certificate, not its key) is
/// handed the provider and decides; the key exchange is still ours.
#[derive(Debug)]
struct WholeCertificate {
    want: Vec<u8>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for WholeCertificate {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() == self.want.as_slice() {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            m,
            c,
            d,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            m,
            c,
            d,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[test]
fn a_callers_verifier_decides_and_the_hybrid_is_still_agreed() {
    let (m, other) = (minted(), minted());
    let (chain, _) = chain_and_key(&m);
    let want = chain[0].as_ref().to_vec();
    let make = |want: Vec<u8>| {
        ignition_tls::client_verified_by(
            |provider| Arc::new(WholeCertificate { want, provider }),
            KeyExchange::PostQuantumOnly,
        )
        .unwrap()
    };
    let (port, seen) = serve_once(ours(&m, KeyExchange::PostQuantumOnly));
    assert_eq!(
        connect(Arc::new(make(want.clone())), port).unwrap(),
        NamedGroup::X25519MLKEM768
    );
    assert_eq!(seen.recv().unwrap(), Some(NamedGroup::X25519MLKEM768));
    let (port, seen) = serve_once(ours(&other, KeyExchange::PostQuantumOnly));
    assert!(connect(Arc::new(make(want)), port).is_err());
    assert_eq!(seen.recv().unwrap(), None);
}

#[test]
#[cfg(feature = "ureq")]
fn a_ureq_agent_carries_a_callers_verifier() {
    let m = minted();
    let (chain, _) = chain_and_key(&m);
    let want = chain[0].as_ref().to_vec();
    let config = ignition_tls::client_verified_by(
        |provider| Arc::new(WholeCertificate { want, provider }),
        KeyExchange::PostQuantumFirst,
    )
    .unwrap();
    let (port, seen) = serve_once(ours(&m, KeyExchange::PostQuantumFirst));
    let agent = ignition_tls::agent_with(config).build();
    let body = agent
        .get(&format!("https://localhost:{port}/"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert_eq!(body, "ok");
    assert_eq!(seen.recv().unwrap(), Some(NamedGroup::X25519MLKEM768));
}

#[test]
fn the_platform_trust_builds_for_both_kinds() {
    for kx in [KeyExchange::PostQuantumFirst, KeyExchange::PostQuantumOnly] {
        let tls = client(Trust::Platform, kx).unwrap();
        assert!(tls.verifier.is_none());
    }
}

#[test]
fn the_server_speaks_http_1_1_only() {
    let m = minted();
    assert_eq!(
        ours(&m, KeyExchange::PostQuantumFirst).alpn_protocols,
        vec![b"http/1.1".to_vec()]
    );
}

// --- the ureq adapter ---------------------------------------------------------

#[test]
#[cfg(feature = "ureq")]
fn a_ureq_agent_from_the_adapter_agrees_the_hybrid() {
    let m = minted();
    let (port, seen) = serve_once(ours(&m, KeyExchange::PostQuantumFirst));
    let tls = client(Trust::Pinned(m.pin.clone()), KeyExchange::PostQuantumFirst).unwrap();
    let agent = ignition_tls::agent(tls).build();
    let body = agent
        .get(&format!("https://localhost:{port}/"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert_eq!(body, "ok");
    assert_eq!(seen.recv().unwrap(), Some(NamedGroup::X25519MLKEM768));
}

#[test]
#[cfg(feature = "ureq")]
fn a_web_agent_builds_for_both_kinds_and_trusts_only_the_web_roots() {
    for kx in [KeyExchange::PostQuantumFirst, KeyExchange::PostQuantumOnly] {
        let m = minted();
        let (port, seen) = serve_once(ours(&m, kx));
        let agent = ignition_tls::web_agent(kx).build();
        assert!(
            agent
                .get(&format!("https://localhost:{port}/"))
                .call()
                .is_err()
        );
        assert_eq!(seen.recv().unwrap(), None);
    }
}

#[test]
#[cfg(feature = "ureq")]
fn a_post_quantum_only_ureq_agent_refuses_a_classical_server() {
    let m = minted();
    let (port, seen) = serve_once(classical_server(&m));
    let tls = client(Trust::Pinned(m.pin.clone()), KeyExchange::PostQuantumOnly).unwrap();
    let agent = ignition_tls::agent(tls).build();
    assert!(
        agent
            .get(&format!("https://localhost:{port}/"))
            .call()
            .is_err()
    );
    assert_eq!(seen.recv().unwrap(), None);
}
