# Tetherless

Text chat for a small group of friends, with post-quantum end-to-end encryption and no central server. Voice, files and screen sharing are planned.

> **Experimental and unaudited.** Do not rely on it for sensitive conversations.

What works today is a **command-line text client for Windows**. A first **desktop window** can also make or join a group, invite people and chat, but it is not ready for real use.

## What works, and what is planned

| Feature | Status |
|---|---|
| Encrypted group text chat | Works |
| Single-use invites, safety numbers, adding and removing people | Works |
| Friends carrying messages for people who are offline | Works |
| The same message order for everyone, with late messages marked | Works |
| Repairing the group when two admins change it at once | Works |
| Encrypted profile on disk | Works |
| Desktop app | Being built (M2a). A first window can make or join a group, invite people, chat, show notifications, ask for an optional passphrase, and open where you left it |
| Backups and moving to another PC | Planned (M2a) |
| Direct connections and voice | Planned (M3) |
| Someone who can take over if the owner's profile is lost, and replacing a stolen profile | Planned (after voice, before friends rely on the app) |
| Direct messages between two people | Planned (M2b, after voice) |
| Channels only some members can read | Planned (M2b, after voice) |
| Files and GIFs | Planned (M4) |
| Screen sharing | Planned (M5) |
| Installer and signed updates | Planned (M6) |

Plans can change.

## How it connects

Today every connection goes through a relay, a server that passes on data it cannot read.

```mermaid
flowchart LR
    A["Alice's app"] -->|Encrypted message| R["Public relay"]
    R -->|Encrypted message| B["Ben's app"]
```

- The app uses the public relays run by n0, the company behind [iroh](https://github.com/n0-computer/iroh). A relay can see your IP address, who you connect to, when, and roughly how much you send. It cannot read your messages.
- Other members do not see your IP address.
- Without a relay, you can read your history and write messages, but nothing is sent until one answers.

From M3, friends who have verified each other will connect directly where their networks allow it. We also want verified friends to be able to reconnect when no relay works. Neither is built yet.

## Try it

You need Windows and:

- [Rust](https://rustup.rs). The right version installs itself from `rust-toolchain.toml`.
- Visual Studio 2022 C++ build tools
- CMake
- [Strawberry Perl](https://strawberryperl.com), which OpenSSL needs to build. If the build picks up another Perl, such as Git's, set `OPENSSL_SRC_PERL` to `C:/Strawberry/perl/bin/perl.exe`.

If the code is in a synced folder such as OneDrive, set `CARGO_TARGET_DIR` to a folder outside it.

```
cargo run --release --locked -p tetherless-cli -- --profile some-folder
```

Without `--profile`, it uses the `Tetherless` folder in `%LOCALAPPDATA%`. To lock a new profile with a passphrase as well, add `--passphrase` the first time you open it, and every time after that. A forgotten passphrase cannot be reset.

| Type | To |
|---|---|
| `/create` | Start a group |
| `/invite` | Make an invite for one person, valid for 24 hours. Only the owner and admins can. Send it privately, and keep the program open until they have joined |
| `/join INVITE` | Join a group |
| `/verify WHO` | Show the safety number to compare with someone |
| `/stats` | See the delay to each friend, and how fast your messages are confirmed |
| `/help` | See every command |

Anything else you type is sent as a message. [Testing with a friend](docs/FRIEND_TEST.md) walks through it all.

**Saved formats can still change.** A newer version may not open an older profile. It leaves it unchanged, and you start a new group.

**There are no backups yet.** If you lose the profile folder or your Windows account, you lose that identity and its messages.

## Documents

- [Protocol](docs/PROTOCOL.md): how it works, and what is planned
- [Threat model](docs/THREAT_MODEL.md): what it protects, who can see what, and known weaknesses
- [Decisions](docs/decisions): why it works this way
- [History](docs/HISTORY.md): what was built when, and ideas we turned down
- [Security policy](SECURITY.md): how to report a problem

## How it is made

AI assistants, mainly Claude, write most of the code and documents, directed by the project owner. AI has also reviewed the code, with reviewers that had not seen the author's reasoning. That finds real problems, but it does not replace an independent audit by human experts, and there has not been one.

## Working on the code

```
cargo test --workspace --locked
```

The page inside the desktop window has its own tests. They need [Node.js](https://nodejs.org) 26, and Edge or Chrome, which they open without a window:

```
cd apps/desktop
npm ci
npm test
```

`npm run app`, in the same folder, builds the window as `tetherless-desktop.exe`. Start it with `--profile some-folder`. The first time, it asks whether you want a passphrase. You can turn that on or off, or change it, in Settings. It cannot open a profile that the command-line client has open.

Install [gitleaks](https://github.com/gitleaks/gitleaks), then turn on the commit checks once per clone:

```
git config core.hooksPath .githooks
```

They block commits containing likely secrets or Windows user folder paths. They also require a GitHub no-reply email address and UTC commit times. In PowerShell, run `$env:TZ = 'UTC'` before committing.

Read the [review checklist](docs/REVIEW.md) before opening a pull request.

## Licence

[AGPL-3.0-only](LICENSE). If you distribute a modified version, or let people use one over a network, you must offer them its source code. Contributions are accepted under the same licence.
