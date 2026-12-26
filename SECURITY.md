# Security policy

This project is experimental and has not been independently audited.

Report vulnerabilities privately: open the repository's **Security** tab and choose **Report a vulnerability**.
Do not open a public issue.

## Rules for contributors

- Do not write cryptographic primitives. Use the reviewed libraries already in the workspace.
- Never log keys, plaintext, invites or peer IP addresses.
- Every parser that takes network input needs a size limit and a fuzz target in `fuzz/`. They run on every pull request, and for longer every night.
- Enable the commit checks described in `README.md` before your first commit.
- New dependencies must pass `cargo deny check`.
