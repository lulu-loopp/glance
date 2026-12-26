//! QUIC over the socket a punch went through (see `docs/p2p.md`, "The tunnel"): the knocker connects, the owner
//! accepts, each presenting the certificate it is paired by and taking only the other's pinned fingerprint. A stream
//! carries one TCP connection to one of the owner's services: its first byte names the service.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::{CertifiedKey, Signer, SigningKey, SingleCertAndKey};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureAlgorithm, SignatureScheme};
use sha2::{Digest, Sha256};

use crate::candidates::toward;

/// What the tunnel's TLS is told it is for.
const ALPN: &[u8] = b"glance-p2p/1";
/// Sent while nothing else is, so a mobile network's NAT keeps the mapping (dropped after 30 s of nothing).
const KEEP_ALIVE: Duration = Duration::from_secs(15);
/// The path given up after this long with nothing heard.
const IDLE: Duration = Duration::from_secs(40);
/// How long a handshake is given.
const HANDSHAKE_WITHIN: Duration = Duration::from_secs(10);

/// The certificate a device is paired by (DER) and how it signs as it.
#[derive(Clone)]
pub struct Identity {
    pub certificate: Vec<u8>,
    pub key: Key,
}

/// How a device signs as its certificate: with the key itself (PKCS#8, as DER), or by asking what holds a key that
/// never leaves it (a phone's key store) to sign, ECDSA on P-256 over SHA-256, the signature as DER (none: it did not).
#[derive(Clone)]
pub enum Key {
    Pkcs8(Vec<u8>),
    Held(Signs),
}

/// What signs as a key held elsewhere (see `Key::Held`): the signature, or none where it did not sign.
pub type Signs = Arc<dyn Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync>;

/// A certificate's fingerprint as devices are paired by it: SHA-256 of its DER, 64 capital hex digits.
pub fn fingerprint(certificate: &[u8]) -> String {
    Sha256::digest(certificate).iter().map(|byte| format!("{byte:02X}")).collect()
}

/// The runtime the tunnels' work is done on, made as the first is.
fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("glance-p2p").enable_all().build().expect("a runtime"))
}

/// ring, as the helper's own TLS is: it builds for Android and Windows with no assembler or CMake (aws-lc-rs, which
/// rustls now prefers for its post-quantum key exchange, needs both).
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A tunnel to a peer, both sides proven to be the certificates they are paired by.
pub struct Tunnel {
    endpoint: quinn::Endpoint,
    connection: quinn::Connection,
}

impl Tunnel {
    /// From `socket` (the punch's), connect to the owner at `to`, presenting `me`, taking only the certificate of
    /// fingerprint `pin`.
    pub fn connect(socket: UdpSocket, to: SocketAddr, me: &Identity, pin: &str) -> io::Result<Tunnel> {
        let mut tls = rustls::ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(other)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned::new(pin)))
            .with_client_cert_resolver(Arc::new(SingleCertAndKey::from(certified(me)?)));
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let mut client = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls).map_err(other)?));
        client.transport_config(transport());
        let to = toward(&socket, to);
        runtime().block_on(async move {
            let mut endpoint = quinn::Endpoint::new(quinn::EndpointConfig::default(), None, socket, Arc::new(quinn::TokioRuntime))?;
            endpoint.set_default_client_config(client);
            let connecting = endpoint.connect(to, "glance").map_err(other)?;
            let connection = within(connecting).await?;
            Ok(Tunnel { endpoint, connection })
        })
    }

    /// On `socket` (the punch's), take the knocker's connection, presenting `me`, taking only the certificate of
    /// fingerprint `pin`.
    pub fn accept(socket: UdpSocket, me: &Identity, pin: &str) -> io::Result<Tunnel> {
        let mut tls = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(other)?
            .with_client_cert_verifier(Arc::new(Pinned::new(pin)))
            .with_cert_resolver(Arc::new(SingleCertAndKey::from(certified(me)?)));
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let mut server = quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).map_err(other)?));
        server.transport_config(transport());
        runtime().block_on(async move {
            let endpoint = quinn::Endpoint::new(quinn::EndpointConfig::default(), Some(server), socket, Arc::new(quinn::TokioRuntime))?;
            let incoming = tokio::time::timeout(HANDSHAKE_WITHIN, endpoint.accept()).await.ok().flatten().ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "no connection came"))?;
            let connection = within(incoming.accept().map_err(other)?).await?;
            Ok(Tunnel { endpoint, connection })
        })
    }

    /// Where the peer is, as the tunnel last heard it.
    pub fn peer(&self) -> SocketAddr {
        crate::candidates::canonical(self.connection.remote_address())
    }

    /// The knocker's side of `service`: a port on `127.0.0.1` each connection to which is carried to the service.
    pub fn forward(&self, service: u8) -> io::Result<u16> {
        let connection = self.connection.clone();
        runtime().block_on(async move {
            let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            let port = listener.local_addr()?.port();
            tokio::spawn(async move {
                loop {
                    let accepted = tokio::select! {
                        accepted = listener.accept() => accepted,
                        _ = connection.closed() => return,
                    };
                    let Ok((mut tcp, _)) = accepted else { continue };
                    let connection = connection.clone();
                    tokio::spawn(async move {
                        let Ok((mut send, receive)) = connection.open_bi().await else { return };
                        if send.write_all(&[service]).await.is_err() {
                            return;
                        }
                        let mut stream = tokio::io::join(receive, send);
                        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                    });
                }
            });
            Ok(port)
        })
    }

    /// The owner's side: each stream the knocker opens is carried to `127.0.0.1` at the port `ports` gives its service
    /// (none: the stream is refused). Returns once the tunnel is closed.
    pub fn serve(&self, ports: impl Fn(u8) -> Option<u16> + Send + Sync + 'static) {
        let connection = self.connection.clone();
        let ports = Arc::new(ports);
        runtime().block_on(async move {
            while let Ok((send, mut receive)) = connection.accept_bi().await {
                let ports = ports.clone();
                tokio::spawn(async move {
                    let mut service = [0u8];
                    if receive.read_exact(&mut service).await.is_err() {
                        return;
                    }
                    let Some(port) = ports(service[0]) else { return };
                    let Ok(mut tcp) = from_across(port).await else { return };
                    let mut stream = tokio::io::join(receive, send);
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                });
            }
        });
    }

    /// Whether the tunnel is still open.
    pub fn is_open(&self) -> bool {
        self.connection.close_reason().is_none()
    }

    /// Wait till the tunnel is closed, by either side or by the path going quiet.
    pub fn closed(&self) {
        runtime().block_on(self.connection.closed());
    }

    pub fn close(&self) {
        self.connection.close(0u32.into(), b"done");
        let endpoint = self.endpoint.clone();
        runtime().block_on(async move { tokio::time::timeout(Duration::from_secs(1), endpoint.wait_idle()).await.ok() });
    }
}

/// The address the owner's side connects to its services from, `127.0.0.2`: a service tells what came across from what
/// this device asks of itself (from `127.0.0.1`), and trusts it no more than any other address.
pub const ACROSS: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// A connection to the service at `port` on `127.0.0.1`, from `ACROSS`.
async fn from_across(port: u16) -> io::Result<tokio::net::TcpStream> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind(SocketAddr::from((ACROSS, 0)))?;
    socket.connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.connection.close(0u32.into(), b"done");
    }
}

async fn within(connecting: quinn::Connecting) -> io::Result<quinn::Connection> {
    match tokio::time::timeout(HANDSHAKE_WITHIN, connecting).await {
        Ok(connected) => connected.map_err(|error| io::Error::new(io::ErrorKind::ConnectionRefused, error)),
        Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "the handshake was not finished")),
    }
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut transport = quinn::TransportConfig::default();
    // (BBR, by the rate the path delivers: a path across the Pacific that loses packets however little is sent on it
    // was left at 5 KB/s by CUBIC, which slows at each loss, and carried 0.7 MB/s by this, measured 2026-12-26.)
    transport.congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()));
    transport.keep_alive_interval(Some(KEEP_ALIVE));
    transport.max_idle_timeout(Some(IDLE.try_into().expect("an idle timeout QUIC takes")));
    Arc::new(transport)
}

/// `me`'s certificate with what signs as it.
fn certified(me: &Identity) -> io::Result<CertifiedKey> {
    let key: Arc<dyn SigningKey> = match &me.key {
        Key::Pkcs8(der) => provider().key_provider.load_private_key(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der.clone()))).map_err(other)?,
        Key::Held(sign) => Arc::new(Held(sign.clone())),
    };
    Ok(CertifiedKey::new(vec![CertificateDer::from(me.certificate.clone())], key))
}

/// A key held elsewhere (see `Key::Held`): it signs with ECDSA on P-256 over SHA-256 alone.
#[derive(Clone)]
struct Held(Signs);

impl std::fmt::Debug for Held {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("Held")
    }
}

impl SigningKey for Held {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        offered.contains(&SignatureScheme::ECDSA_NISTP256_SHA256).then(|| Box::new(self.clone()) as Box<dyn Signer>)
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::ECDSA
    }
}

impl Signer for Held {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rustls::Error> {
        (self.0)(message).ok_or_else(|| rustls::Error::General("the key did not sign".into()))
    }

    fn scheme(&self) -> SignatureScheme {
        SignatureScheme::ECDSA_NISTP256_SHA256
    }
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

/// Takes only the certificate of one fingerprint, its handshake signatures checked as any.
#[derive(Debug)]
struct Pinned {
    fingerprint: String,
    provider: Arc<CryptoProvider>,
}

impl Pinned {
    fn new(fingerprint: &str) -> Pinned {
        Pinned { fingerprint: fingerprint.to_ascii_uppercase(), provider: provider() }
    }

    fn taken(&self, certificate: &CertificateDer) -> Result<(), rustls::Error> {
        if fingerprint(certificate) == self.fingerprint {
            Ok(())
        } else {
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
        }
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, certificate: &CertificateDer, _: &[CertificateDer], _: &ServerName, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        self.taken(certificate).map(|_| ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, message: &[u8], certificate: &CertificateDer, signed: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, certificate, signed, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], certificate: &CertificateDer, signed: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, certificate, signed, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

impl ClientCertVerifier for Pinned {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(&self, certificate: &CertificateDer, _: &[CertificateDer], _: UnixTime) -> Result<ClientCertVerified, rustls::Error> {
        self.taken(certificate).map(|_| ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, message: &[u8], certificate: &CertificateDer, signed: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, certificate, signed, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], certificate: &CertificateDer, signed: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, certificate, signed, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests;
