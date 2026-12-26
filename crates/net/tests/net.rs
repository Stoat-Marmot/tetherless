use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, endpoint::presets, test_utils::run_relay_server,
    tls::CaTlsConfig,
};
use rustls::crypto::aws_lc_rs;
use tetherless_net::{Error, Link, Net, Relays};

async fn pair() -> (Link, Link) {
    let (map, _, relay) = run_relay_server().await.unwrap();
    let a = Net::start([1; 32], Relays::Test(map.clone()))
        .await
        .unwrap();
    let b = Net::start([2; 32], Relays::Test(map)).await.unwrap();
    let (id, url) = b.address(None).await;
    let (dialled, accepted) = tokio::join!(
        async {
            let mut link = a.connect(&id, &url).await.unwrap();
            link.writer.write(b"first").await.unwrap();
            link
        },
        async {
            let mut link = b.accept().await.unwrap().finish().await.unwrap();
            assert_eq!(link.reader.read(100).await.unwrap(), b"first");
            link
        }
    );
    // Keep everything alive for the test.
    std::mem::forget((relay, a, b));
    (dialled, accepted)
}

/// `Link::new` refuses any connection that is not post-quantum, so reaching here proves it.
#[tokio::test(flavor = "multi_thread")]
async fn both_ends_share_a_channel_secret_that_is_new_each_time() {
    let (a, b) = pair().await;
    assert_eq!(a.channel, b.channel);
    assert!(a.dialled && !b.dialled);
    assert_ne!(a.channel, pair().await.0.channel);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_says_how_it_is_doing() {
    let (mut a, mut b) = pair().await;
    for _ in 0..20 {
        a.writer.write(b"ping").await.unwrap();
        b.reader.read(100).await.unwrap();
    }
    for link in [&a, &b] {
        let quality = link.monitor.quality().unwrap();
        assert!(quality.relay && quality.sent > 0, "{quality:?}");
        assert!(quality.lost <= quality.sent, "{quality:?}");
        assert!(!quality.delay.is_zero());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_frames_are_refused() {
    let (mut a, mut b) = pair().await;
    a.writer.write(&[0; 101]).await.unwrap();
    assert!(matches!(b.reader.read(100).await, Err(Error::TooLarge)));
}

/// The same client connects with post-quantum support and is rejected without it.
#[tokio::test(flavor = "multi_thread")]
async fn classical_only_peer_is_refused() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let net = Net::start([1; 32], Relays::Test(map.clone()))
        .await
        .unwrap();
    let (id, url) = net.address(None).await;
    let addr = EndpointAddr::new(EndpointId::from_bytes(&id).unwrap())
        .with_relay_url(url.parse().unwrap());

    for (group, allowed) in [
        (aws_lc_rs::kx_group::X25519MLKEM768, true),
        (aws_lc_rs::kx_group::X25519, false),
    ] {
        let mut provider = aws_lc_rs::default_provider();
        provider.kx_groups = vec![group];
        let client = Endpoint::builder(presets::Empty)
            .crypto_provider(provider.into())
            .relay_mode(RelayMode::Custom(map.clone()))
            .ca_tls_config(CaTlsConfig::insecure_skip_verify())
            .bind()
            .await
            .unwrap();
        let addr = addr.clone();
        let dial = tokio::spawn(async move {
            let conn = client.connect(addr, b"tetherless/0").await.ok()?;
            let (mut send, recv) = conn.open_bi().await.ok()?;
            send.write_all(b"hello").await.ok()?;
            Some((client, conn, send, recv))
        });
        let started = std::time::Instant::now();
        let outcome = net.accept().await.unwrap().finish().await;
        assert_eq!(outcome.is_ok(), allowed);
        // A rejection, not our own 20 second timeout.
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        dial.abort();
    }
}

/// A member could name their own server as a relay to learn everyone's IP address.
#[tokio::test(flavor = "multi_thread")]
async fn strangers_relays_are_never_contacted() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let net = Net::start([1; 32], Relays::Test(map)).await.unwrap();
    let trap = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/", trap.local_addr().unwrap());
    let (id, _) = net.address(None).await;
    assert!(matches!(
        net.connect(&id, &url).await,
        Err(Error::UntrustedRelay)
    ));
    let visit = tokio::time::timeout(std::time::Duration::from_secs(2), trap.accept()).await;
    assert!(visit.is_err(), "nothing connected to it");
}
