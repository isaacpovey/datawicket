use rcgen::{CertificateParams, CertifiedIssuer, KeyPair};

/// The only name on the server's certificate.
pub const LOCAL_NAME: &str = "localhost";

pub struct Certificates {
    pub authority: String,
    pub server: String,
    pub server_key: String,
}

impl Certificates {
    pub fn generate() -> Self {
        let mut authority = CertificateParams::default();
        authority.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let authority =
            CertifiedIssuer::self_signed(authority, KeyPair::generate().unwrap()).unwrap();
        let key = KeyPair::generate().unwrap();
        let server = CertificateParams::new([LOCAL_NAME.to_owned()])
            .unwrap()
            .signed_by(&key, &authority)
            .unwrap();
        Self {
            authority: authority.pem(),
            server: server.pem(),
            server_key: key.serialize_pem(),
        }
    }
}
