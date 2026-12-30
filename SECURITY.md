# Security policy

This project is experimental and has not been independently audited. Only the newest code on `main` gets fixes.

## Reporting a problem

Report it privately: open the repository's **Security** tab and choose **Report a vulnerability**. Do not open a public issue.

Please include:

- What someone could do with it, and what they would need first, such as being a member of the group
- The commit you looked at
- Steps or a test that shows it, if you have one

Use made-up data. Never include real keys, passphrases, invites, messages, IP addresses, screenshots of real chats, crash files or a real profile.

This is a small hobby project, so we cannot promise how fast we will answer. Please give us a chance to fix the problem before you publish it. We will describe it openly once it is fixed, and credit you if you want. There is no bug bounty.

Problems we already know about are in the [threat model](docs/THREAT_MODEL.md#known-weaknesses).

## Rules for contributors

- Do not write cryptographic primitives. Use the reviewed libraries already in the workspace.
- Never log keys, passphrases, plaintext, invites or peer IP addresses.
- Every parser that takes network input needs a size limit and a fuzz target in `fuzz/`. They run on every pull request, and for longer every night.
- Enable the commit checks described in `README.md` before your first commit.
- New Rust dependencies must pass `cargo deny check`. New packages for the window must pass `npm audit --package-lock-only` in `apps/desktop`. GitHub runs both.
