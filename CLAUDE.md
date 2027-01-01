# Tetherless

Decentralised voice and chat app in Rust. Read `docs/THREAT_MODEL.md` and `docs/PROTOCOL.md` before changing `crypto` or `net` code.

## Commands
- `cargo test --workspace --locked`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo fmt --all --check`
- `cargo deny check`
- In `apps/desktop`, for the page inside the window: `npm ci`, `npm test` (opens Edge or Chrome unseen), `npm run build`

## Review
- Go through `docs/REVIEW.md` before opening a pull request.
- Every bug found adds a test and a line in that file.
- Correct the documents in the same pull request as the change. That file says which.
- Do not leave a bug unfixed without telling the project owner and getting their yes, even if it is small or rare.
- `PROPTEST_CASES=200 cargo test --workspace --locked --test random_group` tries more random groups than usual.

## Invariants
- Connections accept only the `X25519MLKEM768` key exchange. No classical fallback.
- The relay-only endpoint has no IP transport and never shares an IP address.
- Direct endpoint IDs go only to verified contacts.
- Relays, mailboxes and friends carrying direct messages only ever hold ciphertext.
- No feature may depend on a mailbox node or any other always-on machine, except a relay.
- Never log keys, plaintext, invites or IP addresses.
- MLS groups use only the ML-DSA-44 suite in `docs/decisions/0002-mls-ciphersuite.md`.
- Commit with `TZ=UTC` and the hook in `.githooks` enabled. Never use `--no-verify`.
- No custom cryptographic primitives.
- Voice uses constant bitrate with DTX off by default.

## Status
`spikes/` is throwaway proof code. Do not build product code on it.
