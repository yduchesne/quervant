//! The internal mTLS Tonic/Prost transport.
//!
//! Responsibilities owned here: TLS identity extraction, trusted transport
//! configuration, generated wire mapping, the server/client transport, accepted
//! connection bounds and framed-status mapping. Domain contracts live in
//! [`crate::service`] and contain no transport types.

#[allow(dead_code)]
pub(crate) mod authority;
#[allow(dead_code)]
pub(crate) mod authority_codec;
#[allow(dead_code)]
pub(crate) mod authority_wire;
pub mod client;
mod codec;
mod incoming;
#[allow(dead_code)]
pub(crate) mod lifecycle;
#[allow(dead_code)]
pub(crate) mod lifecycle_codec;
#[allow(dead_code)]
pub(crate) mod lifecycle_wire;
pub mod server;
pub mod tls;
pub mod wire;

pub use client::{
    CallError, ClientConfig, ProbeReader, ProtocolViolation, RpcClient, TransportFailure,
};
pub use server::{RpcServer, ServerConfig, ServerError, ServiceStatsHandle, StartupError};
pub use tls::{ClientTlsMaterial, ServerTlsMaterial};

/// Test-only TLS material helpers. These never contain private keys: they exist
/// so unit tests can exercise configuration validation without generating PKI.
#[cfg(test)]
pub(crate) mod test_support {
    use super::tls::ClientTlsMaterial;

    pub(crate) const PEM_CERT: &[u8] =
        b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    pub(crate) const PEM_KEY: &[u8] =
        b"-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n";

    pub(crate) fn client_material() -> ClientTlsMaterial {
        ClientTlsMaterial::new(
            PEM_CERT.to_vec(),
            PEM_KEY.to_vec(),
            PEM_CERT.to_vec(),
            "localhost",
        )
        .expect("client material")
    }
}
