# Security policy

This project is experimental and has not been independently audited.

Report vulnerabilities privately to the repository owner. Do not open a public issue.
A dedicated private reporting channel must be in place before the repository becomes public.

## Rules for contributors

- Do not write cryptographic primitives. Use the reviewed libraries already in the workspace.
- Never log keys, plaintext, invites or peer IP addresses.
- Every parser that takes network input needs a size limit and a fuzz target.
- New dependencies must pass `cargo deny check`.
