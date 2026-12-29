# 0011: One voice codec, easy to replace

Date: 2026-12-26. Status: approved by the project owner. Not built. Planned for M3.

## Decision

Opus is the only codec. Everything that knows about Opus sits in one small module, so a better one could replace it later. There are no plugins, no second codec and no choosing between codecs at connection time.

- The module turns sound into packets and back. It gets no keys, network access or names, and writes no sound to logs or disk.
- A codec number goes inside the encrypted part of each packet. An app that does not know the number refuses the packet and says that an update is needed.
- A new codec needs its own review, licence check and fuzz target.

## Privacy

- The code that sends packets enforces the constant size, not the codec. Sizes change only with the bitrate or frame length, never with what is being said.
- Packets keep the same size and pace while someone is quiet, muted or not pressing push-to-talk. They then hold encrypted silence. Otherwise a relay or internet provider could see exactly when someone talks.
- This does not hide being in a call, or for how long.

## Security

- When receiving, a packet is decrypted and its sender checked before the decoder sees it.
- Opus is written in C and reads data from other members, who may run modified apps. Packet and output sizes are limited, and the decoder gets a fuzz target.
- An app stops playing someone who keeps sending invalid sound, and offers to try again. Lost or late packets never count.

## Costs

- Sending silence uses about 1 Mbps of upload in an 8-person call at 128 kbps, and about 2 Mbps with 15 people.
- Changing codec later would apply to a whole channel, since each person sends the same stream to everyone.

## Still to check

Whether a mature decoder in Rust exists, or the Opus decoder can easily run in a restricted process. Either is used only if it causes no problems for the app. Otherwise the remaining risk goes in the threat model.
