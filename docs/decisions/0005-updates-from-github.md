# 0005: Updates come from this repository's GitHub releases

Date: 2026-12-25. The project owner asked for updates straight from the repository. The details below are proposed, to be built in M6.

## Decision

- The app checks this repository's **releases** and installs the ready-made Windows build. It never downloads and compiles source code.
- Every release is signed with a key that is kept off GitHub. The app has the matching public key built in and refuses anything else.
- The app never installs an older version than the one it has.
- It tells the user what is new and asks before installing. It never restarts during a call.
- A release happens only when the owner publishes one. Merging a change does not ship it.

## Why sign, if it comes from our own repository

Whoever controls the GitHub account could otherwise run any program on every member's PC, and read their messages before encryption. With a separate key, taking over the account is not enough.

The signing key needs a safe offline backup. If it is lost, everyone must reinstall by hand.

## Costs

- GitHub sees the IP address of anyone who checks for updates. Checks send nothing about the user or community, and can be turned off.
- Windows Smart App Control can block programs without a recognised publisher certificate. The project owner decided not to buy one. People can choose to run the app past the unknown publisher warning, but Smart App Control offers no exception for a single app, so it may not run where that is on. Our own update signature is separate, costs nothing, and stays.
- Protocol changes must allow for members who have not updated yet.
