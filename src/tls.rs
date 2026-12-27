//! Optional HTTPS on the home network (Settings → Connect). Browsers only allow some things on a
//! secure page: keeping the screen on, and an installed app that opens while the computer is off.
//!
//! Phosphor makes its own small certificate authority, once, and the tablet trusts it once (by
//! installing ca.pem). That authority can only vouch for home-network names and addresses (name
//! constraints), so even if its key leaked it couldn't be used to fake a real website. The server
//! certificate is remade whenever the computer's address changes, and before it runs out.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use rcgen::{BasicConstraints, CertificateParams, CustomExtension, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use tokio::net::{TcpListener, TcpStream};
use rustls::pki_types::pem::PemObject;
use tokio_rustls::server::TlsStream;

/// Server certificates last 397 days (Apple's limit is 398) and are remade 30 days before.
const SERVER_DAYS: i64 = 397;
const RENEW_DAYS: i64 = 30;

/// How the secure address is doing, for Settings → Connect.
#[derive(Default, Clone)]
pub struct Status {
    pub port: Option<u16>,
    pub error: Option<String>,
    pub fingerprint: Option<String>,
}

pub struct Tls {
    /// SHA-256 of the authority's certificate, to compare with what a device shows.
    pub ca_fingerprint: String,
    pub config: Arc<rustls::ServerConfig>,
}

fn dir(data: &Path) -> PathBuf {
    data.join("tls")
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// The certificate authority's certificate (PEM), making it on first use.
pub fn ca(data: &Path) -> Result<(String, KeyPair)> {
    let d = dir(data);
    std::fs::create_dir_all(&d)?;
    let (cert, key) = (d.join("ca.pem"), d.join("ca.key"));
    if let (Ok(c), Ok(k)) = (std::fs::read_to_string(&cert), std::fs::read_to_string(&key))
        && let Ok(kp) = KeyPair::from_pem(&k) {
            return Ok((c, kp));
        }
    let kp = KeyPair::generate()?;
    let mut p = CertificateParams::default();
    let host = gethostname::gethostname().to_string_lossy().to_string();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::OrganizationName, "Phosphor");
    dn.push(DnType::CommonName, format!("Phosphor on {host}"));
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    let now = time::OffsetDateTime::now_utc();
    p.not_before = now - time::Duration::days(1);
    p.not_after = now + time::Duration::days(3650);
    // Limits on what it may vouch for, marked non-critical: browsers that understand them (Chrome,
    // Firefox, Android) still hold it to them, and Apple's, which turned the whole chain down when they
    // were critical, can't refuse it over them.
    let mut nc = CustomExtension::from_oid_content(&[2, 5, 29, 30], name_constraints(&host));
    nc.set_criticality(false);
    p.custom_extensions = vec![nc];
    let c = p.self_signed(&kp)?;
    write_private(&key, &kp.serialize_pem())?;
    std::fs::write(&cert, c.pem())?;
    Ok((c.pem(), kp))
}

/// What the authority may vouch for: private address ranges and home-network names, as the DER of
/// a NameConstraints extension (RFC 5280 4.2.1.10), permitted subtrees only.
fn name_constraints(host: &str) -> Vec<u8> {
    fn der(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut v = vec![tag];
        let n = content.len();
        if n < 0x80 {
            v.push(n as u8);
        } else {
            let len = n.to_be_bytes();
            let skip = len.iter().take_while(|b| **b == 0).count();
            v.push(0x80 | (len.len() - skip) as u8);
            v.extend(&len[skip..]);
        }
        v.extend(content);
        v
    }
    fn mask(len: usize, prefix: usize) -> Vec<u8> {
        (0..len).map(|i| { let bits = prefix.saturating_sub(i * 8).min(8); (0xffu16 << (8 - bits)) as u8 }).collect()
    }
    let mut subtrees = Vec::new();
    let mut ip = |addr: &[u8], prefix: usize| subtrees.extend(der(0x30, &der(0x87, &[addr, &mask(addr.len(), prefix)].concat())));
    for (a, n) in [([10, 0, 0, 0], 8), ([172, 16, 0, 0], 12), ([192, 168, 0, 0], 16), ([127, 0, 0, 0], 8), ([169, 254, 0, 0], 16), ([100, 64, 0, 0], 10)] {
        ip(&a, n);
    }
    let mut fc = [0u8; 16];
    fc[0] = 0xfc;
    ip(&fc, 7);
    let mut fe = [0u8; 16];
    fe[0] = 0xfe;
    fe[1] = 0x80;
    ip(&fe, 10);
    let mut one = [0u8; 16];
    one[15] = 1;
    ip(&one, 128);
    let mut dns = vec!["localhost", "local", "lan", "home", "home.arpa", "internal"].into_iter().map(String::from).collect::<Vec<_>>();
    let h = host.to_lowercase();
    if !h.is_empty() && !h.contains('.') && h.is_ascii() {
        dns.push(h); // a bare computer name
    }
    for n in dns {
        subtrees.extend(der(0x30, &der(0x82, n.as_bytes())));
    }
    der(0x30, &der(0xa0, &subtrees))
}

/// Whether the authority was made by an older Phosphor, with its limits marked critical (which
/// Apple's devices can turn down).
pub fn ca_is_old(data: &Path) -> bool {
    let Ok(pem) = std::fs::read_to_string(dir(data).join("ca.pem")) else { return false };
    let Ok(der) = rustls::pki_types::CertificateDer::from_pem_slice(pem.as_bytes()) else { return false };
    // the NameConstraints OID, then BOOLEAN TRUE (critical)
    der.as_ref().windows(8).any(|w| w == [0x06, 0x03, 0x55, 0x1d, 0x1e, 0x01, 0x01, 0xff])
}

/// Set the authority and the server certificate aside (in tls/replaced-<time>), so new ones are made
/// the next time Phosphor starts. Every device then has to install the new certificate.
pub fn replace_ca(data: &Path) -> Result<()> {
    let d = dir(data);
    let away = d.join(format!("replaced-{}", chrono::Utc::now().format("%Y%m%d-%H%M%S")));
    std::fs::create_dir_all(&away)?;
    for f in ["ca.pem", "ca.key", "server.pem", "server.key", "server.txt"] {
        if d.join(f).exists() {
            std::fs::rename(d.join(f), away.join(f))?;
        }
    }
    Ok(())
}

/// Names and addresses this computer answers to, for the server certificate.
pub fn names(lan: &[String]) -> Vec<String> {
    let host = gethostname::gethostname().to_string_lossy().to_lowercase();
    let mut v = vec!["localhost".to_string(), "127.0.0.1".into(), "::1".into()];
    if !host.is_empty() {
        if !host.contains('.') {
            v.push(host.clone());
        }
        v.push(format!("{}.local", host.split('.').next().unwrap_or(&host)));
    }
    v.extend(lan.iter().cloned());
    v.dedup();
    v
}

/// Load (or make) everything needed to serve HTTPS for these names.
pub fn load(data: &Path, names: &[String]) -> Result<Tls> {
    let (ca_pem, ca_key) = ca(data)?;
    let d = dir(data);
    let (cert, key, about) = (d.join("server.pem"), d.join("server.key"), d.join("server.txt"));
    // "v2": certificates from before are made again (their own name is now one the authority may vouch for)
    let want = format!("v2 {}", names.join(" "));
    let now = chrono::Utc::now().timestamp();
    let fresh = std::fs::read_to_string(&about).ok().and_then(|t| {
        let (until, list) = t.split_once('\n')?;
        (list.trim() == want && until.trim().parse::<i64>().ok()? > now + RENEW_DAYS * 86_400).then_some(())
    });
    let (cert_pem, key_pem) = match (fresh, std::fs::read_to_string(&cert), std::fs::read_to_string(&key)) {
        (Some(()), Ok(c), Ok(k)) => (c, k),
        _ => {
            let issuer = Issuer::from_ca_cert_pem(&ca_pem, ca_key).context("reading the certificate authority")?;
            let kp = KeyPair::generate()?;
            let mut p = CertificateParams::new(names.to_vec())?;
            // its own name is one of its addresses, inside the authority's limits: Apple's devices check it too
            let own = names.iter().find(|n| n.parse::<std::net::IpAddr>().is_err() && *n != "localhost").map_or("localhost", String::as_str);
            let mut dn = DistinguishedName::new();
            dn.push(DnType::CommonName, own);
            p.distinguished_name = dn;
            p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
            p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
            p.use_authority_key_identifier_extension = true;
            let t = time::OffsetDateTime::now_utc();
            p.not_before = t - time::Duration::days(1);
            p.not_after = t + time::Duration::days(SERVER_DAYS);
            let c = p.signed_by(&kp, &issuer)?;
            write_private(&key, &kp.serialize_pem())?;
            std::fs::write(&cert, c.pem())?;
            std::fs::write(&about, format!("{}\n{want}\n", now + SERVER_DAYS * 86_400))?;
            (c.pem(), kp.serialize_pem())
        }
    };
    let chain = rustls::pki_types::CertificateDer::pem_slice_iter(cert_pem.as_bytes()).collect::<Result<Vec<_>, _>>()?;
    let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(key_pem.as_bytes())?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?
        .with_no_client_auth().with_single_cert(chain, key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()]; // WebSockets over HTTP/2 aren't worth the trouble here
    let der = rustls::pki_types::CertificateDer::from_pem_slice(ca_pem.as_bytes())?;
    let ca_fingerprint = {
        use sha2::Digest;
        let h = sha2::Sha256::digest(der.as_ref());
        h.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
    };
    Ok(Tls { ca_fingerprint, config: Arc::new(config) })
}

/// A listener for axum that hands over connections once their TLS handshake is done. Handshakes
/// run side by side, so a slow or stuck device can't hold up the others.
pub struct TlsListener {
    rx: tokio::sync::mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    local: SocketAddr,
}

impl TlsListener {
    pub fn new(tcp: TcpListener, config: Arc<rustls::ServerConfig>) -> std::io::Result<TlsListener> {
        let local = tcp.local_addr()?;
        let (tx, rx) = tokio::sync::mpsc::channel(32);
        let acceptor = tokio_rustls::TlsAcceptor::from(config);
        tokio::spawn(async move {
            loop {
                let (sock, addr) = match tcp.accept().await {
                    Ok(x) => x,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(100)).await; // e.g. out of file handles
                        continue;
                    }
                };
                let _ = sock.set_nodelay(true);
                if tx.is_closed() {
                    return; // the server has stopped
                }
                let (acceptor, tx) = (acceptor.clone(), tx.clone());
                tokio::spawn(async move {
                    // plain http sent to the https port, or a device that doesn't trust us yet: just drop it
                    if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(sock)).await {
                        let _ = tx.send((s, addr)).await;
                    }
                });
            }
        });
        Ok(TlsListener { rx, local })
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(x) => x,
            None => std::future::pending().await,
        }
    }
    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_certificates_suit_apple_devices() {
        let data = std::env::temp_dir().join(format!("phosphor-tls-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let names = vec!["localhost".to_string(), "127.0.0.1".into(), "my-pc".into(), "my-pc.local".into(), "192.168.1.20".into()];
        load(&data, &names).unwrap();
        // limits on the authority, but not critical
        assert!(!ca_is_old(&data));
        let ca = std::fs::read_to_string(data.join("tls/ca.pem")).unwrap();
        let der = rustls::pki_types::CertificateDer::from_pem_slice(ca.as_bytes()).unwrap();
        assert!(der.as_ref().windows(5).any(|w| w == [0x06, 0x03, 0x55, 0x1d, 0x1e]), "name constraints are there");
        // the server certificate is called by one of its own names
        let leaf = std::fs::read_to_string(data.join("tls/server.pem")).unwrap();
        let der = rustls::pki_types::CertificateDer::from_pem_slice(leaf.as_bytes()).unwrap();
        assert!(der.as_ref().windows(5).any(|w| w == b"my-pc"));
        if let Ok(keep) = std::env::var("PHOSPHOR_KEEP_TLS_TEST") {
            for f in ["ca.pem", "server.pem"] {
                std::fs::copy(data.join("tls").join(f), Path::new(&keep).join(f)).unwrap();
            }
        }
        // setting it aside: a new authority next time
        replace_ca(&data).unwrap();
        assert!(!data.join("tls/ca.pem").exists());
        load(&data, &names).unwrap();
        assert_ne!(std::fs::read_to_string(data.join("tls/ca.pem")).unwrap(), ca);
        std::fs::remove_dir_all(&data).unwrap();
    }
}
