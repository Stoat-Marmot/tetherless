//! Shared helpers for the spikes. Throwaway code.

use std::sync::Arc;

use iroh::endpoint::{Builder, Connection, Endpoint, presets};
use rustls::{
    NamedGroup,
    crypto::{CryptoProvider, aws_lc_rs},
};

pub const ALPN: &[u8] = b"tetherless/spike/0";

/// A provider that offers the hybrid post-quantum group and nothing else.
pub fn pq_only() -> Arc<CryptoProvider> {
    let mut p = aws_lc_rs::default_provider();
    p.kx_groups = vec![aws_lc_rs::kx_group::X25519MLKEM768];
    Arc::new(p)
}

/// A provider with no post-quantum support, used as the attacker or outdated peer.
pub fn classical_only() -> Arc<CryptoProvider> {
    let mut p = aws_lc_rs::default_provider();
    p.kx_groups = vec![aws_lc_rs::kx_group::X25519];
    Arc::new(p)
}

/// Endpoint builder with no address publishing and no default relays.
pub fn builder(provider: Arc<CryptoProvider>) -> Builder {
    Endpoint::builder(presets::Empty)
        .crypto_provider(provider)
        .alpns(vec![ALPN.to_vec()])
}

/// The key exchange group the TLS handshake really negotiated.
pub fn negotiated_group(conn: &Connection) -> Option<NamedGroup> {
    conn.handshake_data()?
        .downcast::<noq::crypto::rustls::HandshakeData>()
        .ok()?
        .negotiated_key_exchange_group
}
