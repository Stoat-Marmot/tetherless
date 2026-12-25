//! Spike 1: post-quantum-only connections, direct and relayed.
//! Spike 2: a relay-only endpoint does not reveal its IP to the peer.

use std::time::Duration;

use iroh::{
    Endpoint, RelayMode, TransportAddr, endpoint::Connection, test_utils::run_relay_server,
    tls::CaTlsConfig,
};
use rustls::NamedGroup;
use spikes::{ALPN, builder, classical_only, negotiated_group, pq_only};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(20);

async fn connect(client: &Endpoint, server: &Endpoint) -> (Connection, Connection) {
    timeout(WAIT, async {
        tokio::join!(
            async { client.connect(server.addr(), ALPN).await.unwrap() },
            async { server.accept().await.unwrap().await.unwrap() }
        )
    })
    .await
    .expect("connection timed out")
}

async fn ping(from: &Connection, to: &Connection) {
    timeout(WAIT, async {
        let mut tx = from.open_uni().await.unwrap();
        tx.write_all(b"ping").await.unwrap();
        tx.finish().unwrap();
        let mut rx = to.accept_uni().await.unwrap();
        assert_eq!(rx.read_to_end(16).await.unwrap(), b"ping");
    })
    .await
    .expect("ping timed out");
}

/// Every IP address `observer` has learned for `target`.
async fn learned_ips(observer: &Endpoint, target: &Endpoint) -> Vec<String> {
    observer
        .remote_info(target.id())
        .await
        .map(|info| {
            info.addrs()
                .filter(|a| matches!(a.addr(), TransportAddr::Ip(_)))
                .map(|a| format!("{:?}", a.addr()))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn direct_connection_is_post_quantum() {
    let make = || builder(pq_only()).relay_mode(RelayMode::Disabled).bind();
    let (server, client) = (make().await.unwrap(), make().await.unwrap());
    let (c, s) = connect(&client, &server).await;
    ping(&c, &s).await;

    assert_eq!(negotiated_group(&c), Some(NamedGroup::X25519MLKEM768));
    assert_eq!(negotiated_group(&s), Some(NamedGroup::X25519MLKEM768));
    assert!(c.paths().iter().all(|p| p.is_ip()));
}

#[tokio::test]
async fn classical_peer_is_refused() {
    let server = builder(pq_only())
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let client = builder(classical_only())
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let addr = server.addr();
    let accept = tokio::spawn(async move { server.accept().await.unwrap().await.is_err() });
    let result = timeout(WAIT, client.connect(addr, ALPN))
        .await
        .expect("should be refused, not time out");
    assert!(result.is_err(), "a classical-only peer must not connect");
    assert!(accept.await.unwrap(), "server must also see a failure");
}

/// Runs both cases against one relay: the control must leak an IP, the relay-only endpoint must not.
#[tokio::test]
async fn relay_only_endpoint_hides_its_ip() {
    let (map, _url, _relay) = run_relay_server().await.unwrap();
    let make = || {
        builder(pq_only())
            .relay_mode(RelayMode::Custom(map.clone()))
            .ca_tls_config(CaTlsConfig::insecure_skip_verify())
    };

    let peer = make().bind().await.unwrap();
    let hidden = make().clear_ip_transports().bind().await.unwrap();
    let exposed = make().bind().await.unwrap();
    for ep in [&peer, &hidden, &exposed] {
        timeout(WAIT, ep.online()).await.expect("relay not reached");
    }

    // The relay-only endpoint has no socket and advertises no IP.
    assert!(hidden.bound_sockets().is_empty());
    assert_eq!(hidden.addr().ip_addrs().count(), 0);

    // Hidden dials out, then is dialled. Both must stay on the relay.
    let (h1, p1) = connect(&hidden, &peer).await;
    let (p2, h2) = connect(&peer, &hidden).await;
    ping(&h1, &p1).await;
    ping(&p2, &h2).await;
    assert_eq!(negotiated_group(&p1), Some(NamedGroup::X25519MLKEM768));

    // Control: an ordinary endpoint does reveal an IP to the same peer.
    let (e1, pe) = connect(&exposed, &peer).await;
    ping(&e1, &pe).await;

    // Give hole punching time to try.
    let mut control = Vec::new();
    for _ in 0..50 {
        control = learned_ips(&peer, &exposed).await;
        if !control.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;

    assert!(
        !control.is_empty(),
        "control failed: the test cannot detect a leak"
    );
    assert_eq!(learned_ips(&peer, &hidden).await, Vec::<String>::new());
    for conn in [&p1, &p2] {
        assert!(conn.paths().iter().all(|p| p.is_relay()), "left the relay");
    }
}
