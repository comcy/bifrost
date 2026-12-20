//! Mutual TLS 1.3 with pinned certificates. Both sides must know each other's fingerprint:
//! the server so keystrokes only go to our client, the client so only our server can type.

use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    rustls::{
        self, ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig,
        SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::{CryptoProvider, aws_lc_rs as provider},
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
        server::danger::{ClientCertVerified, ClientCertVerifier},
    },
};

use crate::Result;

const ALPN: &[u8] = b"bifrost/1";

pub struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
}

impl Identity {
    pub fn config_dir() -> Result<PathBuf> {
        let base = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME not set")?).join(".config"),
        };
        Ok(base.join("bifrost"))
    }

    pub fn load_or_create(dir: &Path) -> Result<Self> {
        let (cert_path, key_path) = (dir.join("cert.der"), dir.join("key.der"));
        if !cert_path.exists() {
            let new = rcgen::generate_simple_self_signed(vec!["bifrost".to_string()])?;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&key_path)?
                .write_all(&new.signing_key.serialize_der())?;
            fs::write(&cert_path, new.cert.der())?;
        }
        Ok(Identity {
            cert: fs::read(cert_path)?,
            key: fs::read(key_path)?,
        })
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.cert)
    }

    fn chain(&self) -> Vec<CertificateDer<'static>> {
        vec![CertificateDer::from(self.cert.clone())]
    }

    fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.clone()).into()
    }
}

fn fingerprint(der: &[u8]) -> String {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, der)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn acceptor(id: &Identity, peer: &str) -> Result<TlsAcceptor> {
    let provider = Arc::new(provider::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(Pin::new(peer, provider)))
        .with_single_cert(id.chain(), id.private_key())?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

pub fn connector(id: &Identity, peer: &str) -> Result<TlsConnector> {
    let provider = Arc::new(provider::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous() // replaces CA validation with the stricter fingerprint pin below
        .with_custom_certificate_verifier(Arc::new(Pin::new(peer, provider)))
        .with_client_auth_cert(id.chain(), id.private_key())?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(TlsConnector::from(Arc::new(config)))
}

#[derive(Debug)]
struct Pin {
    peer: String,
    provider: Arc<CryptoProvider>,
}

impl Pin {
    fn new(peer: &str, provider: Arc<CryptoProvider>) -> Self {
        Pin {
            peer: peer.to_ascii_lowercase(),
            provider,
        }
    }

    fn check(&self, cert: &CertificateDer<'_>) -> std::result::Result<(), rustls::Error> {
        let got = fingerprint(cert);
        if got == self.peer {
            Ok(())
        } else {
            Err(rustls::Error::General(format!(
                "unknown peer fingerprint {got}"
            )))
        }
    }

    // The pin only says which certificate we expect. The signature proves the peer owns its key.
    fn signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        self.check(end_entity)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 disabled".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for Pin {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        self.check(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 disabled".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// True if a byte makes it from the server to the client.
    async fn connects(server: TlsAcceptor, client: TlsConnector) -> bool {
        let (a, b) = tokio::io::duplex(16 * 1024);
        let serve = async {
            let mut s = server.accept(a).await?;
            s.write_all(b"x").await?;
            s.flush().await
        };
        let fetch = async {
            let name = ServerName::try_from("bifrost").unwrap();
            let mut c = client.connect(name, b).await?;
            c.read_exact(&mut [0]).await
        };
        let (s, c) = tokio::join!(serve, fetch);
        s.is_ok() && c.is_ok()
    }

    #[tokio::test]
    async fn only_pinned_peers_connect() {
        let tmp = std::env::temp_dir().join(format!("bifrost-test-{}", std::process::id()));
        let ids =
            ["server", "client", "evil"].map(|n| Identity::load_or_create(&tmp.join(n)).unwrap());
        let [server, client, evil] = &ids;
        let (s, c, e) = (
            server.fingerprint(),
            client.fingerprint(),
            evil.fingerprint(),
        );

        let ok = |a, b| connects(a, b);
        assert!(
            ok(
                acceptor(server, &c).unwrap(),
                connector(client, &s).unwrap()
            )
            .await
        );
        // Impostor client, then impostor server.
        assert!(!ok(acceptor(server, &c).unwrap(), connector(evil, &s).unwrap()).await);
        assert!(!ok(acceptor(evil, &c).unwrap(), connector(client, &s).unwrap()).await);
        assert_ne!(e, c);
        fs::remove_dir_all(tmp).unwrap();
    }
}
