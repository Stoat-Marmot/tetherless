# History

What was built when, and ideas we turned down. Dates are in UTC.

## Built

| Date | What |
|---|---|
| 2026-12-25 | **M0.** Project foundation, and proof that post-quantum connections, hidden IP addresses, group repair and 510 kbps audio work on one PC ([results](decisions/0001-m0-spike-results.md)) |
| 2026-12-25 | **M1.** Encrypted group text from the command line, with a signed log of who is in the group and an encrypted profile ([pull request 1](https://github.com/Stoat-Marmot/tetherless/pull/1)) |
| 2026-12-25 | Limits on filling the group's log ([3](https://github.com/Stoat-Marmot/tetherless/pull/3)), faster history ([4](https://github.com/Stoat-Marmot/tetherless/pull/4)), and noticing an old copy of a profile before it uses message keys twice ([5](https://github.com/Stoat-Marmot/tetherless/pull/5)) |
| 2026-12-25 | First test between two homes. It passed |
| 2026-12-26 | Tests that try random groups ([6](https://github.com/Stoat-Marmot/tetherless/pull/6)), large histories and damaged data ([7](https://github.com/Stoat-Marmot/tetherless/pull/7)) |
| 2026-12-26 | Limits on stored messages ([8](https://github.com/Stoat-Marmot/tetherless/pull/8)), safer requests for missed messages ([9](https://github.com/Stoat-Marmot/tetherless/pull/9)), and a check before sending a message again when someone new could read it ([10](https://github.com/Stoat-Marmot/tetherless/pull/10)) |
| 2026-12-26 | Documents say plainly what is built and what is planned ([11](https://github.com/Stoat-Marmot/tetherless/pull/11)). `/stats` shows connection quality and how fast messages are confirmed ([12](https://github.com/Stoat-Marmot/tetherless/pull/12)) |
| 2026-12-26 | Fixes for what two audits of the whole app found ([13](https://github.com/Stoat-Marmot/tetherless/pull/13)) |
| 2026-12-27 | Tests for gaps found by breaking the code on purpose ([14](https://github.com/Stoat-Marmot/tetherless/pull/14)) |
| 2026-12-28 | A first desktop window that can chat, without buttons for making or joining a group yet, and fixes for what a review of it found ([15](https://github.com/Stoat-Marmot/tetherless/pull/15)) |
| 2026-12-28 | Messages are in the same order for everyone, late ones are marked, and older ones load as you scroll up. Profiles have a new format, so old test groups do not open ([17](https://github.com/Stoat-Marmot/tetherless/pull/17)) |
| 2026-12-29 | The window shows where you left off, a button jumps to the newest message, and closing asks first if a message is unsent. The page is tested in a real browser ([18](https://github.com/Stoat-Marmot/tetherless/pull/18)) |
| 2026-12-29 | The window can make and join a group. Unused invites are listed and can be cancelled, and removing someone cancels them all ([22](https://github.com/Stoat-Marmot/tetherless/pull/22)) |
| 2026-12-30 | Notifications, unread counts, an icon by the clock and the first settings. Closing the window leaves the app running ([26](https://github.com/Stoat-Marmot/tetherless/pull/26)) |
| 2026-12-30 | An optional passphrase in the window, asked for in a small window that grows into the whole one. It can be turned on, changed or turned off, and each time the database gets a new key. The window opens where you left it ([28](https://github.com/Stoat-Marmot/tetherless/pull/28)) |
| 2026-12-31 | Apps keep what a newer app sends until they are updated, and bring older profiles up to date. Everyone had to update once ([31](https://github.com/Stoat-Marmot/tetherless/pull/31)) |
| 2026-12-31 | Buttons to remove people and choose admins. Only the owner can remove an admin ([32](https://github.com/Stoat-Marmot/tetherless/pull/32)) |
| 2026-12-31 | Nobody can be added back after a split without having asked. Everyone had to update once ([33](https://github.com/Stoat-Marmot/tetherless/pull/33)) |
| 2026-12-31 | Someone who is removed no longer sees the chat, and their app deletes it after 7 to 14 days ([34](https://github.com/Stoat-Marmot/tetherless/pull/34)). Everyone who stays moves to a new address, so the removed person cannot see who is online ([35](https://github.com/Stoat-Marmot/tetherless/pull/35)) |
| 2026-12-31 | Text channels ([36](https://github.com/Stoat-Marmot/tetherless/pull/36)) |
| 2027-01-01 | Mentions, replies and muted channels, and much faster tests on GitHub ([38](https://github.com/Stoat-Marmot/tetherless/pull/38)) |
| 2027-01-01 | An emoji picker ([40](https://github.com/Stoat-Marmot/tetherless/pull/40)), and links that open in the browser ([41](https://github.com/Stoat-Marmot/tetherless/pull/41)) |
| 2027-01-01 | People choose a name, and can give others private nicknames ([42](https://github.com/Stoat-Marmot/tetherless/pull/42)) |
| 2027-01-02 | A wrong PC clock no longer deletes things early, and the app says why it may not reach a friend ([44](https://github.com/Stoat-Marmot/tetherless/pull/44)) |
| 2027-01-02 | The app says so if turning notifications on or off by the clock takes long ([48](https://github.com/Stoat-Marmot/tetherless/pull/48)) |
| 2027-01-02 | Friends can compare safety numbers in the window. The group cannot be changed while nobody else is connected, unless nobody has answered for over a week, and the app warns about a wrong PC clock and a full disk ([49](https://github.com/Stoat-Marmot/tetherless/pull/49)) |
| 2027-01-02 | Leaving a group, deleting one made by mistake, starting with Windows, and light or dark colours ([50](https://github.com/Stoat-Marmot/tetherless/pull/50)) |
| 2027-01-02 | Backups, and moving to another PC so that only one copy of a profile counts. Everyone had to update once ([51](https://github.com/Stoat-Marmot/tetherless/pull/51)) |
| 2027-01-02 | Messages wait for a friend with no time limit, someone who was away is told if messages are missing, and the owner and admins are asked about members who have not been online for 3 months ([53](https://github.com/Stoat-Marmot/tetherless/pull/53)) |
| 2027-01-02 | People can choose a picture ([52](https://github.com/Stoat-Marmot/tetherless/pull/52)) |
| 2027-01-02 | The app no longer thinks that its clock went back when a second begins at the wrong moment ([55](https://github.com/Stoat-Marmot/tetherless/pull/55)) |
| 2027-01-02 | Messages that someone deleted with a chat stay gone if they come back to the group ([56](https://github.com/Stoat-Marmot/tetherless/pull/56)) |
| 2027-01-02 | The app checks after its own changes too that exactly the people on the member list have keys, and repairs itself if its own are wrong ([57](https://github.com/Stoat-Marmot/tetherless/pull/57)) |

The bugs found along the way are listed in the [review checklist](REVIEW.md#when-something-slips-through).

## Turned down

| Idea | Why |
|---|---|
| Ed25519 signatures for group messages | A future quantum computer could forge them ([0002](decisions/0002-mls-ciphersuite.md)) |
| Picking the winner of a split by comparing tags | An admin could retry until they won ([0004](decisions/0004-community-log.md)) |
| A server that someone has to rent or keep on | Members carry each other's messages instead ([0003](decisions/0003-member-carried-delivery.md)) |
| Optional updates | Old versions may have known security problems ([0005](decisions/0005-updates-from-github.md)) |
| A Windows publisher certificate | The cost. Windows may warn about the app or block it ([0005](decisions/0005-updates-from-github.md)) |
| Hiding restricted channels without separate keys | A modified app could read them ([0007](decisions/0007-restricted-channels.md)) |
| Ordering messages by when they arrive | It is different on every PC ([0012](decisions/0012-message-order.md)) |
| Internet time services | They see IP addresses, and ordinary internet time can be faked ([0008](decisions/0008-named-successor.md)) |
| A VPN built into the app | It adds little over an ordinary VPN, and a gap would leak an address the user thinks is hidden ([0010](decisions/0010-relays-and-ip-addresses.md)) |
| Blocking someone | This is for one group of friends. Removing someone is enough |
| Admins who can remove other admins | One bad admin could remove all the others ([0004](decisions/0004-community-log.md)) |
| Locking the app after a while, and asking before a link opens | Not wanted. A passphrase when the app starts is optional |
| An overlay on top of games | Not wanted |
| A second voice codec, or codec plugins | More code that reads untrusted data, for little gain ([0011](decisions/0011-replaceable-voice-codec.md)) |
