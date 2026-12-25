# p2p-voice (working name)

Peer-to-peer text and voice chat with post-quantum end-to-end encryption. No central server.

> **Experimental and unaudited.** Do not rely on it for sensitive conversations.

- [Threat model](docs/THREAT_MODEL.md)
- [Protocol draft](docs/PROTOCOL.md)
- [Security policy](SECURITY.md)

## Status

Milestone 0: foundation and risk spikes. There is no usable app yet.

## Building

Requires Rust (see `rust-toolchain.toml`), CMake and the Visual Studio 2022 C++ build tools.

If the checkout is in a synced folder such as OneDrive, set `CARGO_TARGET_DIR` to a folder outside it.

    cargo test --workspace
