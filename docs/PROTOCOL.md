# Protocol draft

Status: draft, version 0. Nothing here is stable.

## Transport
- iroh (QUIC, TLS 1.3), key exchange restricted to `X25519MLKEM768`.
- Two endpoints per user with unrelated keys: **relay-only** (given to anyone) and **direct** (given only to verified contacts, inside an encrypted message).
- No public address publishing. Invites carry the relay-only endpoint ID and relay URL.

## Groups
- One MLS group per community, using only `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` ([decision](decisions/0002-mls-ciphersuite.md)).
- The online admin with the lowest leaf index commits membership changes.
- If two commits exist for one epoch, all members pick the same winner by a fixed rule. Members on the losing side are re-added. Removals made on either side are applied again.
- Past epochs are kept for at most 7 days.

## Delivery
- Members keep every encrypted community message for up to 7 days and pass on what others are missing ([decision](decisions/0003-member-carried-delivery.md)).
- Messages keep the original sender's encryption and signature, so whoever passes one on cannot change it.
- A sender shows a message as **waiting** until another member confirms storing it.
- Carried direct messages are optional, padded to fixed sizes, limited in number and size, and deleted after 7 days.
- Mailbox nodes are optional. No feature may depend on one.

## Files (proposed defaults, open to change)
- Up to 100 MB per file, any type. Community admins can change the limit.
- Up to 25 MB through a relay.
- Each file has its own random key, sent inside an encrypted message. Chunks are checked for tampering, and transfers can resume.
- Members who have chunks share them with others. Voice always gets bandwidth first.
- Hidden details such as GPS location are removed from images before sending.
- Only images up to 10 MB from verified contacts download automatically.
- Files never open or unpack automatically. Downloads are marked as coming from the internet so Windows can check them.

## Voice
- Opus, 48 kHz, constant bitrate, 6 to 510 kbps per channel.
- 20 ms frames, or 10 ms where a 20 ms frame would not fit in a datagram.
- One frame per QUIC datagram, encrypted with SFrame using keys from the MLS exporter.

## Screen sharing
- Quality: 720p, 1080p, 1440p or 4K, each at 30 or 60 fps. The default is 1080p60. Quality is never raised above the source.
- Hardware encoding only at 1440p and above. AV1 when the sharer and every viewer support it in hardware, otherwise H.264.
- Video goes only to members who choose to watch.
- Viewers with spare upload may forward the stream. Members share the media keys, so encryption alone would let a forwarder alter frames. Forwarded video must also carry proof that it came from the sharer. Forwarding stays off until that is built and tested.
- The app measures upload, suggests a quality and lowers it under strain. Voice always gets bandwidth first.
- The sharer picks **smooth** (protects frame rate) or **sharp** (protects detail).
- Viewers reached through a relay get at most 1080p30 (proposed, open to change).
- Sharing always needs a deliberate choice of window or screen, and shows a visible indicator while active.

Estimated H.264 upload per viewer, to be replaced by measurements in M5:

| | 30 fps | 60 fps |
|---|---|---|
| 720p | 3 Mbps | 5 Mbps |
| 1080p | 5 Mbps | 8 Mbps |
| 1440p | 9 Mbps | 15 Mbps |
| 4K | 20 Mbps | 35 Mbps |

## Open questions
- How to sign forwarded video cheaply, for example one signature covering a short run of frames.
- How long members keep readable history, and whether channels can expire it.
- Exact winner rule for competing commits, and its resistance to manipulation.
- Binding between a user's identity and their two endpoint IDs.
