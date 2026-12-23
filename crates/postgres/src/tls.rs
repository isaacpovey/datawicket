use std::{path::PathBuf, sync::Arc};

use datawicket_core::connection::Tls;
use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature},
    pki_types::{
        CertificateDer, ServerName, UnixTime,
        pem::{self, PemObject},
    },
};

/// Amazon's public roots for RDS, which macOS does not trust. From
/// <https://truststore.pki.rds.amazonaws.com/global/global-bundle.pem>.
const RDS_ROOTS: &[u8] = include_bytes!("../certs/rds-global-bundle.crt");

#[derive(Debug, thiserror::Error)]
pub(crate) enum TlsError {
    #[error("cannot read the root certificate file {path}: {cause}")]
    RootCertificate { path: PathBuf, cause: pem::Error },
    #[error("the root certificate file {0} holds no certificate")]
    NoRootCertificate(PathBuf),
    #[error("cannot set up TLS: {0}")]
    Setup(#[from] rustls::Error),
}

/// Blocks: reads files and the system trust store.
pub(crate) fn client_config(tls: &Tls) -> Result<ClientConfig, TlsError> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()?;
    Ok(match tls {
        Tls::Off => builder.with_root_certificates(RootCertStore::empty()),
        Tls::Unverified => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServer { provider })),
        Tls::Verified { root_certificate } => {
            builder.with_root_certificates(trusted_roots(root_certificate.as_ref())?)
        }
    }
    .with_no_client_auth())
}

fn trusted_roots(own: Option<&PathBuf>) -> Result<RootCertStore, TlsError> {
    let mut roots = RootCertStore::empty();
    // A root that cannot be read is not trusted, so skipping it is safe.
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    roots.add_parsable_certificates(CertificateDer::pem_slice_iter(RDS_ROOTS).flatten());
    for certificate in own.map(read_certificates).transpose()?.unwrap_or_default() {
        roots.add(certificate)?;
    }
    Ok(roots)
}

fn read_certificates(path: &PathBuf) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let certificates = CertificateDer::pem_file_iter(path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|cause| TlsError::RootCertificate {
            path: path.clone(),
            cause,
        })?;
    match certificates.is_empty() {
        true => Err(TlsError::NoRootCertificate(path.clone())),
        false => Ok(certificates),
    }
}

/// For [`Tls::Unverified`]: any certificate will do, but the server must still own its key.
#[derive(Debug)]
struct AcceptAnyServer {
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for AcceptAnyServer {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_rds_certificate_is_usable() {
        let certificates = CertificateDer::pem_slice_iter(RDS_ROOTS)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let (added, ignored) = RootCertStore::empty().add_parsable_certificates(certificates);
        assert!(added > 0);
        assert_eq!(ignored, 0);
    }

    #[test]
    fn a_root_certificate_file_must_exist_and_hold_a_certificate() {
        let verified = |path: &str| {
            client_config(&Tls::Verified {
                root_certificate: Some(path.into()),
            })
        };
        assert!(matches!(
            verified("no-such-file.pem"),
            Err(TlsError::RootCertificate { .. })
        ));
        assert!(matches!(
            verified(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")),
            Err(TlsError::NoRootCertificate(_))
        ));
    }
}
