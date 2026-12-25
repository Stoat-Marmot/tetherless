# 0001: M0 spike results

Date: 2026-12-25. All runs were on one Windows 11 PC over loopback.

| Spike | Result |
|---|---|
| Post-quantum-only connections | Pass. Direct and relayed connections negotiated `X25519MLKEM768`. A classical-only peer was refused. |
| Relay-only endpoint hides its IP | Pass. The peer learned no IP and the connection stayed on the relay. A normal endpoint in the same test did reveal its IP, so the test can detect a leak. |
| MLS fork and recovery | Pass, 12 runs for each of two suites. Members converged, the removal survived, and the removed member could not read later messages. |
| 510 kbps Opus over datagrams | Pass. 1,500 of 1,500 frames arrived, all 638 bytes. 567 kbps per listener before IP and UDP headers. |

## What this does not prove

- Behaviour across real home networks, NATs, packet loss or jitter.
- That the handshake is post-quantum as seen by an independent tool. We read the group from the TLS library and did not capture packets.
- That iroh never puts an IP address in a protocol message the peer discards. We checked what the peer's iroh recorded.
- 510 kbps voice over a relay, or with SFrame encryption added.

## Findings that shape M1

- The first datagram limit was 1,288 bytes. A 20 ms frame is 1,275 bytes, which leaves no room for encryption overhead, so 10 ms frames are required at 510 kbps.
- The rule that picks a fork winner in the spike compares confirmation tags. A member could retry commits until they win. M1 needs a rule that resists this.
- Suite sizes, for a 5-byte message and a commit adding three members:

| Suite | Message | Commit |
|---|---|---|
| X-Wing + Ed25519 (`0x004D`) | 150 bytes | 8,115 bytes |
| X-Wing + ML-DSA-44 (`0x0020`) | 2,506 bytes | 28,470 bytes |

## Open decision

Which suite M1 uses. ML-DSA-44 gives post-quantum authentication of group messages at the cost of larger messages and a younger implementation. Voice is unaffected, because its keys come from the group and audio packets are not signed.
