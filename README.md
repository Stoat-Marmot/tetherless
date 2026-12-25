# Tetherless

Peer-to-peer text and voice chat with post-quantum end-to-end encryption. No central server.

> **Experimental and unaudited.** Do not rely on it for sensitive conversations.

- [Threat model](docs/THREAT_MODEL.md)
- [Protocol draft](docs/PROTOCOL.md)
- [Security policy](SECURITY.md)

## Status

Milestone 1 is done: encrypted text from the command line. The desktop app is next, so there is no app for everyday use yet.

## Building

Requires Rust (see `rust-toolchain.toml`), CMake and the Visual Studio 2022 C++ build tools.

If the checkout is in a synced folder such as OneDrive, set `CARGO_TARGET_DIR` to a folder outside it.

    cargo test --workspace

## Before you commit

Install [gitleaks](https://github.com/gitleaks/gitleaks), then turn on the commit checks once per clone:

    git config core.hooksPath .githooks

They block commits containing likely secrets or Windows user folder paths. They also require a GitHub no-reply email address and UTC commit times. In PowerShell, run `$env:TZ = 'UTC'` before committing.

## Licence

[AGPL-3.0-only](LICENSE). If you distribute a modified version, or let people use one over a network, you must offer them its source code. Contributions are accepted under the same licence.

## Try the test client

This is a plain command-line client for testing, not the app. It uses iroh's public relays, which can see your IP address and when you connect, but not your messages.

```
cargo run -p tetherless-cli -- --profile some-folder
```

Type `/help` for commands. Building on Windows needs the Visual Studio C++ tools, CMake and Strawberry Perl.
