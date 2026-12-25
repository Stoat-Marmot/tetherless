//! Spike 4: constant-bitrate 510 kbps Opus over QUIC datagrams between two processes.
//!
//! Run with no arguments. It starts a second copy of itself as the receiver.

use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use bytes::{BufMut, Bytes, BytesMut};
use iroh::{EndpointAddr, EndpointId, RelayMode, TransportAddr};
use opus::{Application, Bitrate, Channels, Decoder, Encoder};
use spikes::{ALPN, builder, negotiated_group, pq_only};

const RATE: usize = 48_000;
const SECONDS: usize = 15;
type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn encoder() -> Res<Encoder> {
    let mut e = Encoder::new(RATE as u32, Channels::Stereo, Application::Audio)?;
    e.set_bitrate(Bitrate::Bits(510_000))?;
    e.set_vbr(false)?;
    e.set_dtx(false)?;
    Ok(e)
}

/// Two sine tones, a different one per ear.
fn tone(frame: usize, samples: usize) -> Vec<i16> {
    (0..samples)
        .flat_map(|i| {
            let t = (frame * samples + i) as f32 / RATE as f32;
            [440.0, 660.0].map(|hz| ((t * hz * std::f32::consts::TAU).sin() * 9000.0) as i16)
        })
        .collect()
}

#[tokio::main]
async fn main() -> Res<()> {
    match std::env::args().nth(1).as_deref() {
        Some("receive") => receive().await,
        _ => send().await,
    }
}

async fn receive() -> Res<()> {
    let ep = builder(pq_only())
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await?;
    let port = ep
        .bound_sockets()
        .into_iter()
        .find(|s| s.is_ipv4())
        .ok_or("no IPv4 socket")?
        .port();
    println!("{} {port}", ep.id());
    std::io::stdout().flush()?;

    let conn = ep.accept().await.ok_or("closed")?.await?;
    let mut dec = Decoder::new(RATE as u32, Channels::Stereo)?;
    let (mut got, mut late, mut next, mut energy) = (0u32, 0u32, 0u32, 0f64);
    let mut pcm = vec![0i16; RATE / 100 * 2];
    let (mut last, mut worst) = (None::<Instant>, Duration::ZERO);
    while let Ok(d) = conn.read_datagram().await {
        let seq = u32::from_be_bytes(d[..4].try_into()?);
        if seq < next {
            late += 1;
        }
        next = next.max(seq + 1);
        let n = dec.decode(&d[4..], &mut pcm, false)?;
        energy += pcm[..n * 2]
            .iter()
            .map(|s| f64::from(*s).powi(2))
            .sum::<f64>()
            / (n * 2) as f64;
        if let Some(l) = last {
            worst = worst.max(l.elapsed());
        }
        last = Some(Instant::now());
        got += 1;
    }
    let rms = (energy / f64::from(got.max(1))).sqrt();
    println!(
        "received={got} late={late} rms={rms:.0} worst_gap_ms={}",
        worst.as_millis()
    );
    Ok(())
}

async fn send() -> Res<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("receive")
        .stdout(Stdio::piped())
        .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
    let hello = lines.next().ok_or("receiver exited")??;
    let (id, port) = hello.split_once(' ').ok_or("bad hello")?;
    let id: EndpointId = id.parse()?;
    let addr = EndpointAddr::from_parts(
        id,
        [TransportAddr::Ip(format!("127.0.0.1:{port}").parse()?)],
    );

    let ep = builder(pq_only())
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await?;
    let conn = ep.connect(addr, ALPN).await?;
    println!("key exchange: {:?}", negotiated_group(&conn));
    let start_max = conn.max_datagram_size().ok_or("datagrams unsupported")?;

    let mut enc = encoder()?;
    let mut buf = [0u8; 1500];
    let twenty = enc.encode(&tone(0, RATE / 50), &mut buf)?;
    let mut enc = encoder()?;
    let ten = enc.encode(&tone(0, RATE / 100), &mut buf)?;
    println!(
        "frame sizes: 20 ms = {twenty} bytes, 10 ms = {ten} bytes, first max datagram = {start_max}"
    );
    assert!(
        ten + 4 <= start_max,
        "10 ms frames must fit from the first packet"
    );

    let frames = SECONDS * 100;
    let mut sizes = std::collections::BTreeSet::new();
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    let begin = Instant::now();
    for i in 0..frames {
        tick.tick().await;
        let n = enc.encode(&tone(i, RATE / 100), &mut buf)?;
        sizes.insert(n);
        let mut out = BytesMut::with_capacity(n + 4);
        out.put_u32(i as u32);
        out.put_slice(&buf[..n]);
        conn.send_datagram(Bytes::from(out))?;
    }
    let secs = begin.elapsed().as_secs_f64();
    let audio = sizes.iter().next_back().copied().unwrap_or(0) * frames * 8;
    println!(
        "sent={frames} in {secs:.1}s, Opus {:.0} kbps, distinct frame sizes {sizes:?}",
        audio as f64 / secs / 1000.0
    );
    let udp = conn.stats().udp_tx;
    println!(
        "on the wire: {:.0} kbps per listener (UDP payload)",
        udp.bytes as f64 * 8.0 / secs / 1000.0
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    conn.close(0u32.into(), b"done");
    ep.close().await;
    println!("receiver: {}", lines.next().ok_or("no result")??);
    child.wait()?;
    Ok(())
}
