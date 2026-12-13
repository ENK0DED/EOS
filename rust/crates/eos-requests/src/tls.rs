//! TLS of the network transport: rustls 0.23 with the `ring` provider, verifying with the
//! Mozilla roots of `webpki-roots` (requests verifies with the bundle of `certifi`, also
//! Mozilla's; neither the store of the system nor a bundle from the environment is read).
//! Certificate and host name are always verified: no call site of EOS passes
//! `verify=False`. As urllib3 2 sets up its context, the client offers ALPN `http/1.1`
//! and TLS 1.2 or 1.3, and sends the host name (SNI) unless the host is an IP address.

use std::sync::{Arc, OnceLock};

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore};

/// The client settings with the bundled roots and `extra` beside them.
///
/// # Errors
///
/// The text of rustls when `extra` is no certificate it can take as a root.
pub(crate) fn config(extra: Option<&[u8]>) -> Result<Arc<ClientConfig>, String> {
    let mut roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    if let Some(der) = extra {
        roots
            .add(CertificateDer::from(der.to_vec()))
            .map_err(|e| e.to_string())?;
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// The client settings with the bundled roots alone, made once.
///
/// # Errors
///
/// The text of rustls if the settings cannot be made.
pub(crate) fn default_config() -> Result<Arc<ClientConfig>, String> {
    static DEFAULT: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    DEFAULT.get_or_init(|| config(None)).clone()
}

/// A client session for `host` (a DNS name or an IP address, as the URL gives it).
///
/// # Errors
///
/// The text of the port when `host` is no server name rustls takes, or the session
/// cannot be made.
pub(crate) fn session(config: Arc<ClientConfig>, host: &str) -> Result<ClientConnection, String> {
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| format!("EOS TLS: {host:?} is no valid server name"))?;
    ClientConnection::new(config, name).map_err(|e| format!("EOS TLS: {e}"))
}
