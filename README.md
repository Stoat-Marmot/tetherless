# Tetherless

Text chat for a small group of friends, with post-quantum end-to-end encryption and a goal to have zero reliance on a central server of any kind. Voice, files and screen sharing are planned.

> **Experimental and unaudited.** Do not rely on it for sensitive conversations.

What works today is a **desktop app for Windows**, still being built, and an older **command-line version** that can do a few things the window cannot yet. There is no download, so you build it yourself.

## What works, and what is planned

| Feature | Status |
|---|---|
| Encrypted group text chat | Works |
| Text channels, which the owner and admins make | Works |
| Making and joining a group, single-use invites | Works |
| Removing people, choosing admins, leaving | Works |
| Safety numbers | Works |
| Warnings about a wrong PC clock and a full disk | Works |
| Friends carrying messages for people who are offline | Works, for up to 7 days |
| Messages that wait on your PC until a friend connects | Works, with no time limit |
| Asking the owner and admins about someone who has not been online for 3 months | Works |
| The same message order for everyone, with late messages marked | Works |
| Repairing the group when two admins change it at once | Works |
| Encrypted profile on disk | Works |
| Desktop app | Being built (M2a). It can make or join a group, invite and remove people, choose admins, chat in channels, pick emoji, open links, mention and reply to people, choose a name and a picture, give others private nicknames, compare safety numbers, mute channels, show notifications, ask for an optional passphrase, start with Windows, use light or dark colours, leave a group, and open where you left it |
| Backups and moving to another PC | Works |
| Direct connections and voice | Planned (M3) |
| Someone who can take over if the owner's profile is lost, and replacing a stolen profile | Planned (after voice, before friends rely on the app) |
| Direct messages between two people | Planned (M2b, after voice) |
| Channels only some members can read | Planned (M2b, after voice) |
| Installer and signed updates, when friends get the app | Planned (M4) |
| Files and GIFs | Planned (M5) |
| Screen sharing | Planned (M6) |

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

### When someone is offline

Members keep each other's encrypted messages for up to 7 days and pass them on. A message that nobody has received yet waits on your PC for as long as it takes, and goes out when a friend connects. People who joined in the meantime can read it too. If you were away for longer and something is missing, the app says so. History stays on your PC, and nothing deletes it by itself, except if you are removed from the group. Then the chat is hidden at once and deleted after 7 to 14 days, unless you are let back in. The same goes for a channel that the owner or an admin deletes, unless one of them brings it back.

You can also leave a group yourself, at the end of Settings, and keep the chat to read or delete it. Your friends see that you are leaving until an admin's app is online and takes you out. If you are an admin, only the owner's app can. The owner cannot leave yet, but can delete a group that nobody else is in, or that their PC lost the right keys for.

## Try it

You need Windows and:

- [Rust](https://rustup.rs). The right version installs itself from `rust-toolchain.toml`.
- [Node.js](https://nodejs.org) 26
- Visual Studio 2022 C++ build tools
- CMake
- [Strawberry Perl](https://strawberryperl.com), which OpenSSL needs to build. If the build picks up another Perl, such as Git's, set `OPENSSL_SRC_PERL` to `C:/Strawberry/perl/bin/perl.exe`.

If the code is in a synced folder such as OneDrive, set `CARGO_TARGET_DIR` to a folder outside it.

In PowerShell, from the folder with the code:

```
cd apps/desktop
npm ci
npm run app
cd ../..
.\target\release\tetherless-desktop.exe --profile "$env:LOCALAPPDATA\Tetherless-test"
```

If you set `CARGO_TARGET_DIR`, the program is in the `release` folder there instead. Use the same profile folder each time. A different folder is a different person.

[Testing with a friend](docs/FRIEND_TEST.md) walks through it all.

### Closing, locking and notifications

- **The X does not quit.** Once your profile is open, Tetherless keeps running by the clock and still gets messages. Anyone using your PC can open it from there without a passphrase.
- **To quit,** click the icon by the clock and choose Quit. In Settings, you can make the X quit instead.
- **It can start with Windows,** quietly by the clock. That is off until you turn it on in Settings.
- **A passphrase is optional.** It is asked for when Tetherless starts, not each time you open the window. Until you type it, no messages or notifications arrive.
- **A forgotten passphrase cannot be reset.** You can only delete the profile and join again as someone new, with a new invite. If you own the group, it then has no owner for good.
- **Notifications** say who wrote and where, but not what. If several messages are unread, they say how many instead of who. You can change what they show in Settings. In a channel you muted, they come only for mentions of you and replies to you. Windows may keep a copy of what they show.

### The command-line version

```
cargo run --release --locked -p tetherless-cli -- --profile some-folder
```

Without `--profile`, it uses the `Tetherless` folder in `%LOCALAPPDATA%`. To lock a new profile with a passphrase as well, add `--passphrase` the first time you open it, and every time after that. It can open a profile made in the window, but only one of them can have it open at a time.

| Type | To |
|---|---|
| `/create` | Start a group |
| `/invite` | Make an invite for one person, valid for 24 hours. Only the owner and admins can. Send it privately, and keep the program open until they have joined |
| `/join INVITE` | Join a group |
| `/verify WHO` | Show the safety number to compare with someone |
| `/stats` | See the delay to each friend, and how fast your messages are confirmed |
| `/help` | See every command |

Anything else you type is sent as a message.

### Before you rely on it

**Saved formats can still change.** The app brings an older profile up to date when it opens it. Only one from the first test versions, before 28 December 2026, is left unchanged, and you start a new group.

**Save a backup.** If you lose the profile folder or your Windows account, a backup is the only way back to your identity and messages. The Settings have a button for it, and "Move to another PC". The old PC then stops, and you can still read the old messages there.

- Keep the file somewhere other than this PC. Nobody can reset its passphrase, and anyone with both can be you in the group.
- It has only what was there when you saved it, so save a new one now and then. What friends write after that usually comes back by itself, but what you write may not.
- After you use one, you can read everything at once. To write, you wait until an owner or admin is online, whose app lets you in again by itself.
- If you own the group, choose an admin first. Without one, nobody could let you back in.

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

The page inside the desktop window has its own tests. They need Edge or Chrome, which they open without a window:

```
cd apps/desktop
npm ci
npm test
```

Install [gitleaks](https://github.com/gitleaks/gitleaks), then turn on the commit checks once per clone:

```
git config core.hooksPath .githooks
```

They block commits containing likely secrets or Windows user folder paths. They also require a GitHub no-reply email address and UTC commit times. In PowerShell, run `$env:TZ = 'UTC'` before committing.

Read the [review checklist](docs/REVIEW.md) before opening a pull request.

## Licence

[AGPL-3.0-only](LICENSE). If you distribute a modified version, or let people use one over a network, you must offer them its source code. Contributions are accepted under the same licence.
