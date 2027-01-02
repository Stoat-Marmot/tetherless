# 0005: Required updates from this repository's GitHub releases

Date: 2026-12-25, changed 2026-12-26. Status: approved by the project owner, to be built in M4, before friends get the app. Not built, apart from what is under "Needed earlier".

The first version of this decision made updates optional. The project owner changed that, because old versions may have known security problems.

## Decision

- The app checks this repository's **releases** and installs the ready-made Windows build. It never downloads and compiles source code.
- Every release is signed with a key that is kept off GitHub. The app has the matching public key built in and refuses anything else. The signature combines a normal and a quantum-resistant one, from existing libraries.
- An out-of-date app must update before it can be used. While it is open, people get an hour, and calls finish first. The owner can mark an update as urgent.
- If GitHub cannot be reached, the app opens with a warning and keeps trying.
- Friends' apps pass on the signed notice about a new version, so blocking GitHub does not hide it. They also stop accepting connections from versions that are too old.
- The app never installs an older version than the one it has.
- A release happens only when the owner publishes one. Merging a change does not ship it.

## If an update is bad

- The previous program is kept, and put back if the new one does not start properly.
- The owner can publish a new signed notice that lets an older version keep working.
- The installer never touches profiles.

## Why sign, if it comes from our own repository

Whoever controls the GitHub account could otherwise run any program on every member's PC, and read their messages before encryption. With a separate key, taking over the account is not enough.

The signing key needs a safe offline backup. If it is lost, everyone must reinstall by hand.

## Costs

- GitHub sees the IP address of everyone who checks for updates, and checks cannot be turned off. They send nothing about the user or community.
- Someone can change their own copy to lie about its version. This keeps honest members up to date. It does not keep anyone out.
- Windows Smart App Control can block programs without a recognised publisher certificate. The project owner decided not to buy one. People can choose to run the app past the unknown publisher warning, but Smart App Control offers no exception for a single app, so it may not run where that is on.
- Old and new versions must understand each other for the hour that people have to update.

## Needed earlier

Before friends use the desktop app (M2a), apps must tell each other their version, leave room for the signed notice, and give an old version a clear answer.

Since 2026-12-31, apps tell each other their version when they connect, and there is room to say more there, such as the notice. Someone who cannot join because one of the apps is too old is told so. Since 2027-01-01, when the way apps connect changes, an app that calls a friend's and is refused for that says that one of the two needs an update. Apps from before that still say nothing.
