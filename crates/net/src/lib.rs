//! Relay-only, post-quantum-only connections that carry frames of bytes.
//!
//! This endpoint has no IP transport, so it cannot reveal an IP address to a peer. The relay it
//! uses does see one.

use std::{sync::Arc, time::Duration};

use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode, RelayUrl, SecretKey, Watcher,
    endpoint::{
        ConnectError, ConnectingError, Connection, ConnectionError, RecvStream, SendStream,
        TransportErrorCode, presets,
    },
};
use rustls::{
    NamedGroup,
    crypto::{CryptoProvider, aws_lc_rs},
};
use tokio::time::timeout;

/// Apps with a different one cannot connect, and say so. See `Error::OtherVersion`.
const ALPN: &[u8] = b"tetherless/3";
/// What an app answers if it has none of the protocols we offer, as TLS numbers it.
const NO_SUCH_PROTOCOL: u8 = 120;
const CHANNEL_LABEL: &[u8] = b"tetherless/identity/0";
const CONNECT_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the network could not be started")]
    Bind,
    #[error("the address is not valid")]
    BadAddress,
    #[error("that relay is not one we trust")]
    UntrustedRelay,
    #[error("the connection failed or closed")]
    Closed,
    /// Nobody has proved who they are at this point, so a relay could make this up.
    #[error("the other app connects in a different way, so one of the two needs an update")]
    OtherVersion,
    #[error("the connection was not post-quantum")]
    NotPostQuantum,
    #[error("the peer sent too much at once")]
    TooLarge,
}

/// Which relays to use.
#[derive(Clone, Debug)]
pub enum Relays {
    /// iroh's public relays, which the app uses for now. They are free and carry no guarantee.
    Public,
    #[cfg(feature = "test-relay")]
    Test(iroh::RelayMap),
}

/// Offers the hybrid post-quantum key exchange and nothing else, so there is no fallback.
fn post_quantum_only() -> Arc<CryptoProvider> {
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![aws_lc_rs::kx_group::X25519MLKEM768];
    Arc::new(provider)
}

/// The endpoint ID that belongs to a secret.
pub fn endpoint_id(secret: &[u8; 32]) -> [u8; 32] {
    *SecretKey::from_bytes(secret).public().as_bytes()
}

/// Why we could not connect.
fn why(error: &ConnectError) -> Error {
    let source = match error {
        ConnectError::Connection { source, .. } => source,
        ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        } => source,
        _ => return Error::Closed,
    };
    match source {
        ConnectionError::ConnectionClosed(close)
            if close.error_code == TransportErrorCode::crypto(NO_SUCH_PROTOCOL) =>
        {
            Error::OtherVersion
        }
        _ => Error::Closed,
    }
}

#[derive(Clone, Debug)]
pub struct Net {
    endpoint: Endpoint,
    trusted: RelayMap,
    protocol: Vec<u8>,
}

impl Net {
    /// Starts the relay-only endpoint. It works without a relay, and connects when one answers.
    pub async fn start(secret: [u8; 32], relays: Relays) -> Result<Self, Error> {
        Self::start_as(secret, relays, ALPN).await
    }

    /// For tests: like an app that connects in another way.
    #[cfg(feature = "test-relay")]
    pub async fn start_other_version(secret: [u8; 32], relays: Relays) -> Result<Self, Error> {
        Self::start_as(secret, relays, b"tetherless/other").await
    }

    async fn start_as(secret: [u8; 32], relays: Relays, protocol: &[u8]) -> Result<Self, Error> {
        let builder = Endpoint::builder(presets::Empty)
            .crypto_provider(post_quantum_only())
            .secret_key(SecretKey::from_bytes(&secret))
            .alpns(vec![protocol.to_vec()])
            .clear_ip_transports();
        let trusted = match &relays {
            Relays::Public => RelayMode::Default.relay_map(),
            #[cfg(feature = "test-relay")]
            Relays::Test(map) => map.clone(),
        };
        let builder = match relays {
            Relays::Public => builder.relay_mode(RelayMode::Default),
            #[cfg(feature = "test-relay")]
            Relays::Test(map) => builder
                .relay_mode(RelayMode::Custom(map))
                .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify()),
        };
        let endpoint = builder.bind().await.map_err(|_| Error::Bind)?;
        if !endpoint.bound_sockets().is_empty() {
            return Err(Error::Bind);
        }
        Ok(Self {
            endpoint,
            trusted,
            protocol: protocol.to_vec(),
        })
    }

    pub fn id(&self) -> [u8; 32] {
        *self.endpoint.id().as_bytes()
    }

    /// Our endpoint ID and relay. Safe to give to other members: neither contains an IP address.
    ///
    /// Waits until a relay accepts us, and until that relay is not `known`. iroh can take 26
    /// seconds to try again after a slow first check, so never make a user wait for this.
    pub async fn address(&self, known: Option<&str>) -> ([u8; 32], String) {
        self.endpoint.online().await;
        let mut changes = self.endpoint.watch_addr();
        let mut addr = changes.get();
        loop {
            if let Some(relay) = addr.relay_urls().next().map(ToString::to_string)
                && Some(relay.as_str()) != known
            {
                return (*addr.id.as_bytes(), relay);
            }
            addr = match changes.updated().await {
                Ok(addr) => addr,
                Err(_) => std::future::pending().await,
            };
        }
    }

    /// Whether a relay is connected to us right now.
    pub fn on_relay(&self) -> bool {
        // Once it is closed, it goes on giving the last status that it had.
        let relays = self.endpoint.home_relay_status().get();
        !self.endpoint.is_closed() && relays.iter().any(|r| r.is_connected())
    }

    /// Uses only relays we already trust. A relay sees our IP address, so a member who could
    /// name any server as their relay would learn it.
    pub async fn connect(&self, endpoint: &[u8; 32], relay: &str) -> Result<Link, Error> {
        let id = EndpointId::from_bytes(endpoint).map_err(|_| Error::BadAddress)?;
        let relay: RelayUrl = relay.parse().map_err(|_| Error::BadAddress)?;
        if !self.trusted.contains(&relay) {
            return Err(Error::UntrustedRelay);
        }
        let addr = EndpointAddr::new(id).with_relay_url(relay);
        let work = async {
            let conn = self
                .endpoint
                .connect(addr, &self.protocol)
                .await
                .map_err(|e| why(&e))?;
            let (send, recv) = conn.open_bi().await.map_err(|_| Error::Closed)?;
            Link::new(conn, send, recv, true)
        };
        timeout(CONNECT_WAIT, work)
            .await
            .map_err(|_| Error::Closed)?
    }

    /// Waits for the next incoming attempt. `None` means the endpoint has closed.
    pub async fn accept(&self) -> Option<Incoming> {
        self.endpoint.accept().await.map(Incoming)
    }

    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

/// A connection attempt that has not been completed yet.
pub struct Incoming(iroh::endpoint::Incoming);

impl Incoming {
    pub async fn finish(self) -> Result<Link, Error> {
        let work = async {
            let conn = self.0.await.map_err(|_| Error::Closed)?;
            // The dialler always speaks first.
            let (send, recv) = conn.accept_bi().await.map_err(|_| Error::Closed)?;
            Link::new(conn, send, recv, false)
        };
        timeout(CONNECT_WAIT, work)
            .await
            .map_err(|_| Error::Closed)?
    }
}

/// One connection. The other side's identity is not known until both sides prove theirs.
pub struct Link {
    pub reader: Reader,
    pub writer: Writer,
    /// A secret only the two ends of this connection share. Identity proofs sign it.
    pub channel: [u8; 32],
    pub dialled: bool,
    pub monitor: Monitor,
}

impl Link {
    /// The endpoint ID that the other side shows. An altered app sees it too.
    #[cfg(feature = "test-relay")]
    pub fn other_end(&self) -> [u8; 32] {
        *self.monitor.0.remote_id().as_bytes()
    }

    fn new(
        conn: Connection,
        send: SendStream,
        recv: RecvStream,
        dialled: bool,
    ) -> Result<Self, Error> {
        // The TLS setup already guarantees this. Check anyway, since everything depends on it.
        let group = conn
            .handshake_data()
            .and_then(|d| d.downcast::<noq::crypto::rustls::HandshakeData>().ok())
            .and_then(|d| d.negotiated_key_exchange_group);
        if group != Some(NamedGroup::X25519MLKEM768) {
            return Err(Error::NotPostQuantum);
        }
        let mut channel = [0; 32];
        conn.export_keying_material(&mut channel, CHANNEL_LABEL, &[])
            .map_err(|_| Error::Closed)?;
        Ok(Self {
            reader: Reader {
                recv,
                _conn: conn.clone(),
            },
            monitor: Monitor(conn.clone()),
            writer: Writer { send, conn },
            channel,
            dialled,
        })
    }
}

/// Reads how a connection is doing. Keeping one does not keep the connection open.
#[derive(Clone, Debug)]
pub struct Monitor(Connection);

/// How one connection is doing. It never says where the other side is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    pub relay: bool,
    /// Round trip.
    pub delay: Duration,
    /// Packets we sent, and how many of those were lost. A relay can hide loss on the way, which
    /// then shows up as delay.
    pub sent: u64,
    pub lost: u64,
}

/// Why someone who wants to join was turned away. Older apps see that the connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Refusal {
    /// The invite does not work, so trying again is no use.
    BadInvite = 1,
    /// It still works, but something went wrong on our side.
    NotNow = 2,
    /// One of the two apps is too old for this group.
    NeedsUpdate = 3,
}

impl Monitor {
    /// Ends the connection, and tells the other side why, so they can stop waiting.
    pub fn refuse(&self, why: Refusal) {
        self.0.close((why as u32).into(), b"");
    }

    /// Why the other side ended it with `refuse`. `None` if it just went away.
    pub fn refusal(&self) -> Option<Refusal> {
        let Some(ConnectionError::ApplicationClosed(why)) = self.0.close_reason() else {
            return None;
        };
        let all = [Refusal::BadInvite, Refusal::NotNow, Refusal::NeedsUpdate];
        all.into_iter()
            .find(|r| why.error_code == (*r as u32).into())
    }

    /// `None` if no route is in use right now.
    pub fn quality(&self) -> Option<Quality> {
        let paths = self.0.paths();
        let path = paths.iter().find(|p| p.is_selected())?;
        let stats = path.stats();
        // QUIC finds the largest packet that fits by sending some that may be too big. Losing
        // those is normal.
        Some(Quality {
            relay: path.is_relay(),
            delay: stats.rtt,
            sent: stats.sent_packets.saturating_sub(stats.sent_plpmtud_probes),
            lost: stats.lost_packets.saturating_sub(stats.lost_plpmtud_probes),
        })
    }
}

pub struct Reader {
    recv: RecvStream,
    _conn: Connection,
}

impl Reader {
    /// Reads one frame, refusing anything longer than `max` before allocating for it.
    pub async fn read(&mut self, max: usize) -> Result<Vec<u8>, Error> {
        let mut len = [0; 4];
        self.recv
            .read_exact(&mut len)
            .await
            .map_err(|_| Error::Closed)?;
        let len = u32::from_be_bytes(len) as usize;
        if len > max {
            return Err(Error::TooLarge);
        }
        let mut frame = vec![0; len];
        self.recv
            .read_exact(&mut frame)
            .await
            .map_err(|_| Error::Closed)?;
        Ok(frame)
    }
}

pub struct Writer {
    send: SendStream,
    conn: Connection,
}

impl Writer {
    pub async fn write(&mut self, frame: &[u8]) -> Result<(), Error> {
        let len = u32::try_from(frame.len()).map_err(|_| Error::TooLarge)?;
        self.send
            .write_all(&len.to_be_bytes())
            .await
            .map_err(|_| Error::Closed)?;
        self.send.write_all(frame).await.map_err(|_| Error::Closed)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Closing again would replace why it ended, which `refusal` needs.
        if self.conn.close_reason().is_none() {
            self.conn.close(0u32.into(), b"");
        }
    }
}
