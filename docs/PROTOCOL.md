# Protocol draft

Status: draft, version 0. Nothing here is stable.

## Transport
- iroh (QUIC, TLS 1.3), key exchange restricted to `X25519MLKEM768`.
- Two endpoints per user with unrelated keys: **relay-only** (given to anyone) and **direct** (given only to verified contacts, inside an encrypted message).
- Clients connect only to relays on their trusted list, whatever an invite or member says. Otherwise a member could name their own server as a relay and learn everyone's IP address.
- The app opens and works without a relay. It connects when one answers, and tells members if its relay changes.
- Planned for M3: the app shows, for each person, whether the connection is direct, through a relay, or down. It reports the path in use now, not the one it hoped for, and says why when a verified contact is on a relay. It never shows or logs IP addresses.
- No public address publishing. Invites carry the relay-only endpoint ID and relay URL.

## Groups
- One MLS group per community, using only `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` ([decision](decisions/0002-mls-ciphersuite.md)).
- Planned for M2b, after voice: each restricted channel has its own MLS group, so other members cannot decrypt it ([decision](decisions/0007-restricted-channels.md)).
- Only the owner and admins commit membership changes. Each one is a signed header in the community log, and splits are settled by rank ([decision](decisions/0004-community-log.md)).
- Several people joining at once are added in one commit.
- A past epoch's keys are deleted 7 days after the next epoch replaced it, or at the next start if the app was closed. If deleting them fails, the app says so and tries again after a minute, then less often, up to an hour. At most 30 past epochs are kept, however recent. Someone who missed more changes than that asks for older messages again. Requests are carried for 7 days and repeated weekly, up to four times, and when someone who was added before, on any version of the group, is added again, since they may be the author. New requests go before repeated ones, and repeated ones are picked at random, so junk cannot keep out a real one. If the sender stays away for longer than about five weeks, the message is lost to them.
- A newer message can be read after missing up to 100,000 from the same person in one epoch. Beyond 2,000 this is slow and a fake message can cause it, so after a failure the app waits before trying again: 30 seconds at first, then longer, up to an hour.
- Every commit renews its author's keys. Members refuse a commit that does anything its signed header does not say.
- Message lengths are rounded up to a multiple of 256 bytes.
- A removed member is sent their own removal, and nothing after it.

## Delivery
- Members keep every encrypted community message for up to 7 days and pass on what others are missing ([decision](decisions/0003-member-carried-delivery.md)).
- Messages keep the original sender's encryption and signature, so whoever passes one on cannot change it.
- A sender shows a message as **waiting** until another member confirms having it. A member confirms only once they have read it. After a split, confirmations of a copy on the losing side do not count, since the others ignore that copy. The sender offers unconfirmed messages again when two apps compare lists, in case they were read later.
- Each person can have 10,000 messages stored on a device in any 7 days. More from them are refused until there is room, and are not used up by that. Messages a device cannot read have no known author, so they share one limit of 10,000. Messages from before someone joined, or while they were out, have a separate limit of the same size. Refused messages are asked for again once a tenth of that limit is free, since peers then send all of them.
- A message is not sent again to someone who should be able to read a newer copy that is still being carried. Once that copy has expired, the author sends another to whoever still needs it, and anyone who joined in the meantime can read that.
- A message sent again names the posts that carried it before. Apps cannot check that, so they still ask for those posts each week, but say who claims to have answered. Only that person ignores the request. A false claim about someone else's message therefore does nothing. At most 10,000 claims from each person are kept, for seven weeks.
- After a split, someone who comes back may ask for a copy of a message they have already read, because they cannot read that copy. If anyone who joined since would be able to read another, the author first says which posts carried the message. Only an app that has read none of them asks for it again, and it names who told it, so only the author acts on that. Someone who really missed the message therefore waits for one more exchange with the author. The author says this once for as long as it can still reach them, and an app that needs the message repeats that each week for up to seven weeks, in case the author has gone offline.
- An app that is asked for one of its own old requests makes a new one instead, so it says what has been answered since.
- Messages sent again on request may use at most half of their author's 10,000, so asking for many cannot stop the author's new ones. The rest waits, up to 5,000 for each member, and members take turns.
- If the clock goes back, it may be the clock that is wrong now. New items are dated by the latest time seen so far, and stored dates are corrected only after the clock has stayed back for a day.
- Messages that cannot be read are asked for together, up to 500 at a time. The first request goes out at once, and later ones wait from 10 seconds up to an hour.
- Carried direct messages are optional, padded to fixed sizes, limited in number and size, and deleted after 7 days.
- Mailbox nodes are optional. No feature may depend on one. One can run on a small always-on computer and holds only sealed items.

### Message order and late messages

Planned for M2a. The test client shows messages in the order they arrive.

- Each message names the latest messages its sender had seen. It is always shown after those, so a reply never appears above what it answers.
- Otherwise messages are ordered by the time they were written. Clocks can be wrong or faked, so a time in the future counts as the time it arrived.
- A message that arrives late goes where it belongs, marked with both times. A notice at the bottom of the chat points to it, so nobody misses it.
- After being away, a person sees a divider above what they missed.
- A message that nobody else has stored does not expire. If the group's keys have changed, or 7 days have passed, the sender's app encrypts it again with the current keys, using the same message ID so nobody sees it twice. People who joined in the meantime can then read it.

Known gap in the test client: a waiting message is dropped after 7 days. `/history` then says that nobody confirmed it and it is no longer being sent. The sender keeps the text, and the message can still arrive if someone else has a copy.

### How two members sync
1. The dialler proves who they are. The listener answers only a past or present member, or someone holding a valid invite, and then proves itself.
2. They swap lists of community log steps and send what the other lacks, then do the same for encrypted messages.
3. The connection stays open, and new items are passed on as they appear.

A new person sends the invite secret only after the inviter has proved who they are. The list of messages covers the last 4 weeks and at most 200,000. Older ones are still recognised and refused if someone sends them again. The list of steps is sent in full for now. Each side answers one list at a time, and sends what is missing in small amounts. If more than 32 MB is waiting to go to one peer, the connection ends, and they catch up when they reconnect.

Someone who was removed can be invited back with the same profile. If the inviter has not heard about a change that outranks theirs, the invite is on the losing side of a split and does not count, so they need a new one. They keep their history and safety number. They cannot read what was sent while they were out, unless a member missed one of those messages and its author sends it again.

## Storage
- One SQLCipher database per profile, with a random key. Windows locks the key to the user's account, and an optional passphrase adds a second lock (Argon2id, 64 MiB).
- Only one app can have a profile, or any copy of it, open at a time.
- Message keys must never be used twice. The profile counts everything it encrypts, and the same count is kept outside its folder, in the Windows registry. That count is saved before anything is sent.
- A profile that is behind its count was replaced with an older copy. It can still be read, but cannot send or change the group. It discards its unused joining keys and asks an admin to add it back with fresh ones, as after a split.
- The count starts at a random number and its name is a hash made from the secret key, so the registry does not show whose profile it is. Someone who reads it repeatedly could see how often the profile sends.
- Group keys and messages change in one transaction, so a crash cannot leave them out of step.
- Everything one incoming item causes is saved together. Nothing is sent until the keys that encrypted it are saved.
- Deleted rows are overwritten. An SSD may still keep old encrypted copies.

## Files (proposed defaults, open to change)
- Up to 100 MB per file, any type. Community admins can change the limit.
- Up to 25 MB through a relay.
- Each file has its own random key, sent inside an encrypted message. Chunks are checked for tampering, and transfers can resume.
- Members who have chunks share them with others. Voice always gets bandwidth first.
- Hidden details such as GPS location are removed from images before sending.
- Only images up to 10 MB from verified contacts download automatically.
- Files never open or unpack automatically. Downloads are marked as coming from the internet so Windows can check them.

## Invites and contacts
- An invite is single-use, expires, and names the inviter's identity and relay-only endpoint.
- Each side of a connection signs a secret exported from that connection's TLS session, which ties the person to the connection.
- Contacts are verified by comparing a 60-digit safety number. Only then is a direct endpoint shared.

## Voice
- Opus, 48 kHz, constant bitrate, 6 to 510 kbps per channel.
- Planned: optional noise suppression on the speaker's own PC, before encoding and encryption. Never applied to music or bots.
- 20 ms frames, or 10 ms where a 20 ms frame would not fit in a datagram.
- One frame per QUIC datagram, encrypted with SFrame using keys from the MLS exporter.
- Up to 8 people get the channel's chosen bitrate. Up to 12 can join, and the app lowers the bitrate if someone's upload cannot keep up.
- Voice and music have separate bitrates. The suggested voice default is 96 to 128 kbps.

## Bots
- A bot is a separate program that connects to a local interface, so it can use any language.
- An admin adds and removes it. It is always shown as a bot.
- It never joins the MLS group. It receives only commands that start with its prefix, such as `!play`.
- It may send audio to a voice channel. It cannot listen unless an admin allows it.

## Screen sharing
- Quality: 720p, 1080p, 1440p or 4K, each at 30 or 60 fps. The default is 1080p60. Quality is never raised above the source.
- Hardware encoding only at 1440p and above. The app picks the first of AV1, H.265 and H.264 that the sharer can encode and every viewer can decode in hardware. H.264 is always available as the last choice.
- H.265 uses only the support in Windows and the graphics card. The app never bundles its own H.265 software.
- Video goes only to members who choose to watch.
- Viewers with spare upload may forward the stream. Members share the media keys, so encryption alone would let a forwarder alter frames. Forwarded video must also carry proof that it came from the sharer. Forwarding stays off until that is built and tested.
- The app measures upload, suggests a quality and lowers it under strain. Voice always gets bandwidth first.
- The sharer picks **smooth** (protects frame rate) or **sharp** (protects detail).
- Viewers reached through a relay get at most 1080p30 (proposed, open to change).
- Sharing always needs a deliberate choice of window or screen, and shows a visible indicator while active.

Estimated H.264 upload per viewer, to be replaced by measurements in M5:

| | 30 fps | 60 fps |
|---|---|---|
| 720p | 3 Mbps | 5 Mbps |
| 1080p | 5 Mbps | 8 Mbps |
| 1440p | 9 Mbps | 15 Mbps |
| 4K | 20 Mbps | 35 Mbps |

## Names and pictures

Planned for M2a. There are no accounts: a person is their identity key.

- Each person picks a display name and, optionally, a small picture. Both are sent encrypted, and only to their communities.
- Names are not unique. The app warns when two members' names look alike, and always shows who is verified. A name never proves who someone is.
- A private nickname that you set for someone replaces their chosen name on your screen.
- The app shrinks pictures and removes hidden details such as location before sending. It treats received pictures as unsafe: a fixed size limit, still images only, and never loaded from a web address.

## Open questions
- How to sign forwarded video cheaply, for example one signature covering a short run of frames.
- How long members keep readable history, and whether channels can expire it.
- How a bot's audio is encrypted for listeners without giving it the group's media keys.
