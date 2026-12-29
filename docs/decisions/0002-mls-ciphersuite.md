# 0002: MLS ciphersuite

Date: 2026-12-25. Status: accepted by the project owner.

## Decision

Groups use `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` (`0x0020`) and no other suite.

## Why

- Hybrid ML-KEM-768 + X25519 keeps recorded messages private against a future quantum computer.
- ML-DSA-44 stops that same attacker forging group messages. Ed25519 would not.

## Costs

- A 5-byte message is about 2.5 KB instead of 150 bytes. A commit adding three members is about 28 KB instead of 8 KB.
- The signature is not hybrid. If ML-DSA-44 or its implementation is broken, group signatures fail. Connections between peers are still authenticated separately with Ed25519.
- The suite comes from an IETF draft, and its number may change.

## Consequences

- Clients reject groups and key packages that use any other suite.
- Changing suite later means recreating every group, so stored and sent formats carry a version.
- No independent audit has been arranged. If there is one, it must cover the ML-DSA implementation.
