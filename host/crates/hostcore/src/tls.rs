//! TLS 1.3 for the side channel with the Moonlight pairing certificates (ADR-0008).
//!
//! The host presents Vibepollo's server certificate and accepts only a client certificate that
//! is byte-equal to a paired client's. The client pins the host's certificate the same way.
//! No CA chains and no host names: both sides already know the exact certificate to expect.
//!
//! One `rustls` connection serves two threads (the server reads and writes on separate threads),
//! so [`TlsReader`] and [`TlsWriter`] share it behind a mutex, each with its own socket handle.
//! A lock is never held while waiting for the network to deliver data.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ClientConfig, ClientConnection, Connection, DigitallySignedStruct,
    DistinguishedName, Error, ServerConfig, ServerConnection, SignatureScheme,
};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// A slow or silent peer can't hold a handshake (and its thread) open longer than this.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Returns the client certificates allowed right now. Called on every handshake, so a client
/// unpaired in Vibepollo can't connect again.
pub type AllowedClients = dyn Fn() -> Result<Vec<CertificateDer<'static>>, String> + Send + Sync;

/// The certificates of Vibepollo's enabled paired clients, from its `sunshine_state.json`
/// (`root.named_devices[]`). With `session_uuid` (`APOLLO_CLIENT_UUID`), only that client's.
pub fn paired_clients(
    state_json: &str,
    session_uuid: Option<&str>,
) -> Result<Vec<CertificateDer<'static>>, String> {
    let state: serde_json::Value =
        serde_json::from_str(state_json).map_err(|e| format!("state file: {e}"))?;
    let devices = state["root"]["named_devices"]
        .as_array()
        .ok_or("state file has no root.named_devices")?;
    let mut certs = Vec::new();
    for d in devices {
        // Absent in states written before Vibepollo could disable a client: all were enabled.
        let enabled = d["enabled"].as_bool().unwrap_or(true);
        let uuid = d["uuid"].as_str().unwrap_or_default();
        if !enabled || session_uuid.is_some_and(|s| !s.eq_ignore_ascii_case(uuid)) {
            continue;
        }
        let pem = d["cert"].as_str().ok_or("paired client without cert")?;
        certs.push(cert_from_pem(pem.as_bytes())?);
    }
    Ok(certs)
}

/// Whether `addr` (`HOST:PORT`, `[V6]:PORT` or a bare host) is this machine, where `--plain` is
/// allowed. An IP address must be loopback; the only name accepted is `localhost`.
pub fn is_loopback(addr: &str) -> bool {
    if let Ok(ip) = addr.parse::<std::net::IpAddr>() {
        return ip.is_loopback(); // a bare address; "::1" would otherwise split at its last colon
    }
    let host = match addr.rsplit_once(':') {
        Some((h, port)) if !h.is_empty() && port.parse::<u16>().is_ok() => h,
        _ => addr,
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// [`server_config`] from files: Vibepollo's (`credentials/cacert.pem`, `credentials/cakey.pem`,
/// `sunshine_state.json`) for the agent, the test identity's for the fake host. The state file is
/// read again on every handshake.
pub fn server_config_from_files(
    cert: &Path,
    key: &Path,
    state: &Path,
    session_uuid: Option<String>,
) -> Result<Arc<ServerConfig>, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()));
    let state = state.to_owned();
    let allowed = Box::new(move || {
        let json = std::fs::read_to_string(&state)
            .map_err(|e| format!("cannot read {}: {e}", state.display()))?;
        paired_clients(&json, session_uuid.as_deref())
    });
    server_config(&read(cert)?, &read(key)?, allowed)
}

/// Server side: present `cert_pem`/`key_pem` and require a client certificate from `allowed`.
pub fn server_config(
    cert_pem: &[u8],
    key_pem: &[u8],
    allowed: Box<AllowedClients>,
) -> Result<Arc<ServerConfig>, String> {
    let provider = provider();
    let verifier = PairedClientVerifier {
        allowed,
        provider: provider.clone(),
    };
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(vec![cert_from_pem(cert_pem)?], key_from_pem(key_pem)?)
        .map_err(|e| format!("server certificate: {e}"))?;
    Ok(Arc::new(config))
}

/// Client side: present `cert_pem`/`key_pem` and accept only a host certificate byte-equal to
/// `server_cert_pem` (pinned at pairing).
pub fn client_config(
    cert_pem: &[u8],
    key_pem: &[u8],
    server_cert_pem: &[u8],
) -> Result<Arc<ClientConfig>, String> {
    let provider = provider();
    let verifier = PinnedServerVerifier {
        pinned: cert_from_pem(server_cert_pem)?,
        provider: provider.clone(),
    };
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .dangerous() // the "danger" is only that we skip CA chains: the pin is stricter
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(vec![cert_from_pem(cert_pem)?], key_from_pem(key_pem)?)
        .map_err(|e| format!("client certificate: {e}"))?;
    Ok(Arc::new(config))
}

/// Runs the server handshake on `tcp`; fails if the client's certificate isn't allowed.
pub fn accept(tcp: TcpStream, config: Arc<ServerConfig>) -> io::Result<(TlsReader, TlsWriter)> {
    let conn = ServerConnection::new(config).map_err(io::Error::other)?;
    handshake(tcp, conn.into())
}

/// Runs the client handshake on `tcp`.
pub fn connect(tcp: TcpStream, config: Arc<ClientConfig>) -> io::Result<(TlsReader, TlsWriter)> {
    // Any name: the pinned verifier ignores it.
    let name = ServerName::try_from("mosaic-host").expect("valid name");
    let conn = ClientConnection::new(config, name).map_err(io::Error::other)?;
    handshake(tcp, conn.into())
}

fn handshake(tcp: TcpStream, mut conn: Connection) -> io::Result<(TlsReader, TlsWriter)> {
    let timeout = tcp.read_timeout()?;
    tcp.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    tcp.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let mut io = &tcp;
    while conn.is_handshaking() {
        conn.complete_io(&mut io)?;
    }
    while conn.wants_write() {
        conn.write_tls(&mut io)?;
    }
    tcp.set_read_timeout(timeout)?;
    tcp.set_write_timeout(None)?;
    let conn = Arc::new(Mutex::new(conn));
    let reader = TlsReader {
        tcp: tcp.try_clone()?,
        conn: conn.clone(),
        buf: vec![0; 16 * 1024],
    };
    Ok((reader, TlsWriter { tcp, conn }))
}

fn lock(conn: &Mutex<Connection>) -> io::Result<MutexGuard<'_, Connection>> {
    conn.lock()
        .map_err(|_| io::Error::other("TLS state poisoned"))
}

/// Plaintext from the peer. Socket timeouts surface as `WouldBlock`/`TimedOut`, as on a plain
/// `TcpStream`; partial records stay buffered in the connection.
pub struct TlsReader {
    tcp: TcpStream,
    conn: Arc<Mutex<Connection>>,
    buf: Vec<u8>,
}

impl Read for TlsReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            match lock(&self.conn)?.reader().read(out) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {} // no plaintext yet
                other => return other,
            }
            let n = self.tcp.read(&mut self.buf)?; // outside the lock: the writer keeps going
            if n == 0 {
                return Ok(0);
            }
            let mut conn = lock(&self.conn)?;
            let mut data = &self.buf[..n];
            while !data.is_empty() {
                conn.read_tls(&mut data)?;
                if let Err(e) = conn.process_new_packets() {
                    let _ = conn.write_tls(&mut self.tcp); // the alert telling the peer why
                    return Err(io::Error::other(e));
                }
            }
            while conn.wants_write() {
                conn.write_tls(&mut self.tcp)?; // e.g. key updates
            }
        }
    }
}

/// Plaintext to the peer; each write is encrypted and sent before it returns.
pub struct TlsWriter {
    tcp: TcpStream,
    conn: Arc<Mutex<Connection>>,
}

impl Write for TlsWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut conn = lock(&self.conn)?;
        let n = conn.writer().write(data)?;
        while conn.wants_write() {
            conn.write_tls(&mut self.tcp)?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut conn = lock(&self.conn)?;
        conn.writer().flush()?;
        while conn.wants_write() {
            conn.write_tls(&mut self.tcp)?;
        }
        Ok(())
    }
}

/// shortcut: ring has no post-quantum key exchange (deprecated for that in rustls 0.23.48); fine
/// for window titles on a LAN. Switch to aws-lc-rs (needs CMake and NASM on Windows, ADR-0008)
/// if the side channel ever carries long-lived secrets.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

fn cert_from_pem(pem: &[u8]) -> Result<CertificateDer<'static>, String> {
    CertificateDer::from_pem_slice(pem).map_err(|e| format!("certificate PEM: {e}"))
}

fn key_from_pem(pem: &[u8]) -> Result<PrivateKeyDer<'static>, String> {
    PrivateKeyDer::from_pem_slice(pem).map_err(|e| format!("private key PEM: {e}"))
}

#[derive(Debug)]
struct PinnedServerVerifier {
    pinned: CertificateDer<'static>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if end_entity.as_ref() == self.pinned.as_ref() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algs = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algs = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

struct PairedClientVerifier {
    allowed: Box<AllowedClients>,
    provider: Arc<CryptoProvider>,
}

impl std::fmt::Debug for PairedClientVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PairedClientVerifier")
    }
}

impl ClientCertVerifier for PairedClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        let allowed = (self.allowed)().map_err(Error::General)?;
        if allowed.iter().any(|c| c.as_ref() == end_entity.as_ref()) {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algs = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algs = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Test identity in `protocol/test-identity/` (public keys and certs; nothing real trusts them).
#[cfg(test)]
pub(crate) mod test_identity {
    macro_rules! file {
        ($name:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../protocol/test-identity/",
                $name
            ))
        };
    }
    pub const HOST_CRT: &str = file!("host.crt");
    pub const HOST_KEY: &str = file!("host.key");
    pub const CLIENT_CRT: &str = file!("client.crt");
    pub const CLIENT_KEY: &str = file!("client.key");
    pub const OTHER_CRT: &str = file!("other.crt");
    pub const OTHER_KEY: &str = file!("other.key");
    pub const STRANGER_CRT: &str = file!("stranger.crt");
    pub const STATE: &str = file!("sunshine_state.json");
    pub const CLIENT_UUID: &str = "AAAAAAAA-0000-0000-0000-000000000001";
}

#[cfg(test)]
mod tests {
    use super::test_identity::*;
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    fn der(pem: &str) -> CertificateDer<'static> {
        cert_from_pem(pem.as_bytes()).unwrap()
    }

    #[test]
    fn paired_clients_skips_disabled_and_filters_by_session() {
        let all = paired_clients(STATE, None).unwrap();
        assert_eq!(all, vec![der(CLIENT_CRT), der(OTHER_CRT)]);
        assert!(!all.contains(&der(STRANGER_CRT)), "disabled entry");
        let session = paired_clients(STATE, Some(&CLIENT_UUID.to_lowercase())).unwrap();
        assert_eq!(session, vec![der(CLIENT_CRT)]);
        assert!(paired_clients("{}", None).is_err());
    }

    /// Serves one TLS connection that echoes a line; returns the server's handshake result.
    fn echo_server(session: Option<&'static str>) -> (u16, thread::JoinHandle<io::Result<()>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let allowed = Box::new(move || paired_clients(STATE, session));
        let config = server_config(HOST_CRT.as_bytes(), HOST_KEY.as_bytes(), allowed).unwrap();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept()?;
            let (reader, mut writer) = accept(tcp, config)?;
            let mut line = String::new();
            BufReader::new(reader).read_line(&mut line)?;
            writer.write_all(line.as_bytes())
        });
        (port, server)
    }

    fn client(port: u16, crt: &str, key: &str, pin: &str) -> io::Result<String> {
        let config = client_config(crt.as_bytes(), key.as_bytes(), pin.as_bytes()).unwrap();
        let tcp = TcpStream::connect(("127.0.0.1", port))?;
        tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
        let (reader, mut writer) = connect(tcp, config)?;
        writer.write_all(b"ping\n")?;
        let mut line = String::new();
        BufReader::new(reader).read_line(&mut line)?;
        Ok(line)
    }

    #[test]
    fn loopback_means_this_machine_only() {
        for a in [
            "127.0.0.1:48100",
            "localhost:1",
            "[::1]:48100",
            "::1",
            "127.0.0.1",
            "127.9.9.9:5",
        ] {
            assert!(is_loopback(a), "{a}");
        }
        for a in [
            "127.0.0.1.nip.io:48100",
            "10.0.0.5:48100",
            "0.0.0.0:48100",
            "localhost.evil:1",
            "[::]:1",
        ] {
            assert!(!is_loopback(a), "{a}");
        }
    }

    #[test]
    fn server_config_from_files_names_the_missing_file() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/test-identity");
        let state = dir.join("sunshine_state.json");
        let ok =
            server_config_from_files(&dir.join("host.crt"), &dir.join("host.key"), &state, None);
        assert!(ok.is_ok());
        let missing = dir.join("missing.key");
        let err =
            server_config_from_files(&dir.join("host.crt"), &missing, &state, None).unwrap_err();
        assert!(err.contains("missing.key"), "{err}");
    }

    #[test]
    fn the_session_client_gets_through() {
        let (port, server) = echo_server(Some(CLIENT_UUID));
        assert_eq!(
            client(port, CLIENT_CRT, CLIENT_KEY, HOST_CRT).unwrap(),
            "ping\n"
        );
        server.join().unwrap().unwrap();
    }

    #[test]
    fn another_paired_client_is_refused_during_a_session() {
        let (port, server) = echo_server(Some(CLIENT_UUID));
        assert!(client(port, OTHER_CRT, OTHER_KEY, HOST_CRT).is_err());
        assert!(server.join().unwrap().is_err());
    }

    #[test]
    fn the_client_refuses_a_host_it_did_not_pin() {
        let (port, server) = echo_server(None);
        assert!(client(port, CLIENT_CRT, CLIENT_KEY, OTHER_CRT).is_err());
        assert!(server.join().unwrap().is_err());
    }
}
