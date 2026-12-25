# Protocol draft

Status: draft, version 0. Nothing here is stable.

## Transport
- iroh (QUIC, TLS 1.3), key exchange restricted to `X25519MLKEM768`.
- Two endpoints per user with unrelated keys: **relay-only** (given to anyone) and **direct** (given only to verified contacts, inside an encrypted message).
- No public address publishing. Invites carry the relay-only endpoint ID and relay URL.

## Groups
- One MLS group per community.
- The online admin with the lowest leaf index commits membership changes.
- If two commits exist for one epoch, all members pick the same winner by a fixed rule. Members on the losing side are re-added. Removals made on either side are applied again.
- Past epochs are kept for at most 7 days.

## Voice
- Opus, 48 kHz, constant bitrate, 6 to 510 kbps per channel.
- 20 ms frames, or 10 ms where a 20 ms frame would not fit in a datagram.
- One frame per QUIC datagram, encrypted with SFrame using keys from the MLS exporter.

## Open questions
- Choice of MLS suite: Ed25519 or ML-DSA-44 signatures.
- Exact winner rule for competing commits, and its resistance to manipulation.
- Binding between a user's identity and their two endpoint IDs.
