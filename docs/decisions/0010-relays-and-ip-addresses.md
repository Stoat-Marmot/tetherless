# 0010: Relays and hiding IP addresses

Date: 2026-12-26. Status: approved by the project owner. Not built. Planned for M3 and M6.

## Problem

Today everything goes through the public relays that one company, n0, runs for free for development and hobby use. They are speed-limited and come with no promise that they will stay up. If they stopped, nobody could connect.

## Decision

### Direct connections
Two people who have verified each other connect directly where their networks allow it, for everything from text to screen sharing. Otherwise that pair uses a relay. Joining, and finding each other, still use a relay.

### "Always use a relay"
One optional setting, off by default.

| Choice | Who sees your IP address |
|---|---|
| **Off** | The relay, and friends where you have both verified each other |
| **On** | Only the relay |

- With it on, the direct endpoint is not started and its ID is given to nobody.
- It adds delay and lowers the limit for screen sharing. Voice keeps the channel's bitrate.
- It cannot make friends forget an address they have already seen.
- People who want to hide their address from the relay too can use a VPN for the whole PC.

### Not depending on one company
- Voice and screen sharing use the public relays as they are. If the relays' limits cause problems in real tests, we look at this again.
- People can add a relay by hand (M3). A relay named in an invite or by a member is never used by itself, because a relay sees IP addresses.
- The built-in list can change through a signed notice, without a new version of the app (M6).
- Keep a tested way to run our own relay (M6). Nothing has to be rented.

### Goal: reconnecting without a relay
Friends who have verified each other should be able to keep using the app if every relay disappeared, as far as their networks allow. It is planned for M3. The details will be written here when it is built. Encryption and identity checks will be the same as on every other route, and it will be off for anyone who always uses a relay. Someone new will still need a relay to join.

## Turned down

- **A VPN built into the app.** It adds little over an ordinary VPN, is a lot of sensitive code to maintain, and any part of the app that missed it would leak an address the user thinks is hidden.
- **A setting to use only one network connection.** We could not promise that it never leaks on Windows.
