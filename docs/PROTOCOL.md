# Protocol draft

Status: draft, version 0. Nothing here is stable.

[Part 1](#part-1-built) describes what the code does today. [Part 2](#part-2-planned) is not built, and may change.

## Words used here

| Word | Meaning |
|---|---|
| **Community** | One group of people and its chats |
| **Relay** | A server that passes on encrypted data between two apps |
| **Post** | One encrypted item sent to the community, such as a message |
| **Carry** | Keep a post and pass it on to members who are missing it |
| **Read** | The app has decrypted a message. It does not mean that a person has looked at it |
| **Step** | One signed change to who is in the community |
| **Commit** | The encryption library's half of a step, which changes the group's keys |
| **Epoch** | The time between two commits. Each has its own keys |
| **Split** | Two versions of the community, after two admins changed it without hearing from each other |

# Part 1: built

## Transport
- iroh (QUIC, TLS 1.3), key exchange restricted to `X25519MLKEM768`. There is no fallback.
- Each app has one endpoint, which is **relay-only**. It has no IP transport, so it cannot give another member an IP address.
- Apps connect only to relays on their trusted list, whatever an invite or member says. Otherwise a member could name their own server as a relay and learn everyone's IP address. The list is iroh's public relays.
- Without a relay, the app opens and you can read history and write messages. Nothing is sent until one answers. The app tells members if its relay changes.
- No public address publishing. Invites carry the relay-only endpoint ID and relay URL.

## Groups
- One MLS group per community, using only `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` ([decision](decisions/0002-mls-ciphersuite.md)).
- Only the owner and admins change who is in it. Each change is a signed step in the community log, and splits are settled by rank ([decision](decisions/0004-community-log.md)).
- Several people joining at once are added in one commit.
- Every commit renews its author's keys. Members refuse a commit that does anything its signed step does not say.
- After every commit, also one of its own, the app checks that exactly the people on the signed member list have the group's keys. If they differ after a change of its own, it does not save or send that change, and says so. Only a fault in the app can cause that. The notice stays until a change by anyone works, or the app restarts. Until then the app waits a minute before it tries to repair the group by itself again, then longer each time, up to an hour.
- The app checks the same when it opens, after it stopped a change, and when a copy of the profile is used again. If its keys were already for other people than the list says, others cannot read what it sends. Everyone checks each change, so the others should still have the right keys. From then on it can be read, but not send or change the group, and it asks to be added back with fresh keys, as [an old copy](#noticing-an-old-copy) does. The app of the owner or an admin does that by itself. If there is no admin, or each of them has asked to leave, the owner is told that nobody can. An owner who waits for this can delete the group from their PC and make a new one, since perhaps no admin will ever be online again.
- Message lengths are rounded up to a multiple of 256 bytes.
- A removed member is sent their own removal, and nothing after it. An app that needs an update to understand the removal goes on sending to them until then.

### Old keys
- An epoch's keys are deleted 7 days after the next epoch replaced it, or at the next start if the app was closed. If it was closed for over a day, it first [checks its clock](#clocks).
- At most 30 past epochs are kept, however recent. Someone who missed more changes than that asks for older messages again.
- If deleting keys fails, the app says so and tries again after a minute, then less often, up to an hour.

### Messages that arrive out of order
- A newer message can be read after missing up to 100,000 from the same person in one epoch.
- Beyond 2,000 this is slow, and a fake message can cause it. After a failure the app waits before trying again: 30 seconds at first, then longer, up to an hour.

## Delivery

Members keep every encrypted community message for up to 7 days and pass on what others are missing ([decision](decisions/0003-member-carried-delivery.md)). Messages keep the original sender's encryption and signature, so whoever passes one on cannot change it.

```mermaid
sequenceDiagram
    participant A as Alice
    participant B as Ben
    participant C as Cara
    Note over A,C: Cara is offline
    A->>B: Encrypted message
    Note over B: Ben's app decrypts it
    B-->>A: Confirmed
    Note over A,C: Alice leaves, and Cara comes back
    C->>B: Messages I already have
    B->>C: The encrypted message she is missing
```

Every arrow goes through a relay.

### Confirming
- A sender sees a message as **waiting** until another member's app confirms it. An app confirms only once it has decrypted the message. That does not mean that everyone has it, or that a person has seen it.
- After a split, confirmations of a copy on the losing side do not count, however old, since the others ignore that copy.
- A message written on the losing side is sent again on the winning side. If the group still has someone who had been removed when it was written, it waits until they are gone, and its author sees it as unconfirmed. It goes out once that person is gone.
- The sender offers unconfirmed messages again when two apps compare lists, in case they were read later.

### Expiry
- A message is carried for 7 days. After that, it reaches someone only if its author sends it again: because they ask for it, or because nobody has confirmed it.

### Messages nobody has confirmed
- A message that no other app has confirmed waits on its author's PC, with no time limit. After 7 days nobody carries the encrypted copy any more, and after a removal or a split those who are still there may not be able to read it. So once another member is connected and has said what happened to the group, the author's app encrypts it again with the current keys. Someone who has left sends nothing.
- It keeps its message ID, so nobody sees it twice. Its date stays the same too, so it comes up in its place and can be marked as late.
- Anyone who is in the group at that moment can read it. That includes people who joined while it waited, and what someone wrote while they were alone in the group.
- It is not sent again while someone else could still read a copy that is carried, and not while the group has someone who had been removed when it was written, if that removal did not count in the end. Someone who was invited back counts as new, and can read it. In a deleted channel it waits until the channel is back.
- At most 200 go out at once, the oldest first. Once someone's app has sent 5,000 messages in 7 days, new ones included, the rest wait until there is room again.
- A message that an older version of the app had already stopped sending stays that way, and still says that nobody confirmed it. Otherwise years of them could go out at once.

### Coming back after a long time
- If an app was without company for 7 days or more, friends may no longer carry what was sent in between. Each message names those before it, so the app can tell that some are missing.
- The window then says, in each channel where that is so, "Welcome back. Messages before 3 June aren't available." The date is that of the first message that is there again.
- It says so only if what came in the first day back names a message that the app does not have, and a minute has passed, since that one may still be on its way. What was already missing before the break does not count, such as what was sent before the person joined. In a channel that they knew before, but had nothing from, the app cannot tell the two apart and says nothing.
- It goes away when the missing messages turn up, or when the person closes it. What the person deleted with a chat does not count as missing. The app remembers the last four times away that still have one. The app still asks for what it knows it could not read.

### Members who have been away for months
- About once a week, an app signs its address again with that day's date, if it [believes its clock](#clocks). Members pass that on like any [signed address](#how-two-members-sync), so the others know that someone was there without ever being online at the same time.
- Each app notes when each member was last there: from that date, from their latest message, or because they were connected. A date in the future counts as now. If an app finds that its own address has such a date, because its clock was wrong once, it still signs again each week, a day later each time. Changes of less than a day are not saved. Counting starts when the app first hears of someone, or with the update that brought this.
- After 90 days, the window asks: "Sam hasn't been online for 3 months. Are they still part of the group?" It asks the owner about everyone, and an admin only about those they could remove. Nobody is asked about someone who is leaving.
- **Still here** is saved in that profile only, and the question comes back after another 90 days. **Manage** opens the menu beside that person. Nothing is ever done by itself.
- Someone who was away themselves may simply not have heard. So the app asks only once it had company on three days since it was last away for 7 days, and heard from someone in the last 7 days. After a start it waits until it has been on a relay for 10 minutes.

### Asking for a missed message
- An app that cannot read a message asks for it, up to 500 at a time. The first request goes out at once, and later ones wait from 10 seconds up to an hour.
- Requests are carried for 7 days and repeated weekly, up to four times. They are also repeated when someone who was added before, on any version of the group, is added again, since they may be the author.
- If the author stays away for longer than about five weeks, the message is lost to the person who missed it. The exception is below, under "When someone new could read it".
- New requests go before repeated ones, and repeated ones are picked at random, so junk cannot keep out a real one.
- An app that is asked for one of its own old requests makes a new one instead, so it says what has been answered since.

### Sending a message again
- Only the author sends a message again. It has the same message ID, so nobody sees it twice.
- It is not sent again to someone who should be able to read a newer copy that is still being carried. Once that copy has expired, the author sends another to whoever still needs it.
- It names the posts that carried it before. Apps cannot check that, so they still ask for those posts each week, but say who claims to have answered. Only that person ignores the request, so a false claim about someone else's message does nothing. At most 10,000 claims from each person are kept, for seven weeks. Messages the app still needs have a separate limit of the same size.

### When someone new could read it
After a split, someone who comes back may ask for a copy of a message they have already read, because they cannot read that copy. Sending it again could show it to someone who joined since. So:

1. The author first says which posts carried the message.
2. Only an app that has read none of them asks again. It names who told it, so only the author acts on that.
3. The author then sends it, and anyone in the group at that moment can read it.

Someone who really missed the message therefore waits for one more exchange with the author. The author says this once for as long as it can still reach them. An app that needs the message repeats its request each week for up to seven weeks, in case the author has gone offline. If it was closed for longer than that, it asks once more when it opens.

### Message order
Apps that have the same messages show them in the same order, whatever order they arrived in ([decision](decisions/0012-message-order.md)).

- Each message names up to 8 of the latest messages its author's app had. It is always shown below those, so an answer never appears above its question. The names are hashes of whole messages, so two messages can never each claim to come after the other.
- A message's time is when it was written, by its author's clock. If a message it comes after has a later time, it takes that time instead, and goes just below.
- If two messages would be in the same place, the date their authors gave decides, and then the hash. Both are the same everywhere.
- When a message arrived never affects the order, since that differs between devices.
- If something a message names arrives later, the message moves below it, and so does whatever follows.
- A message is marked as late if it goes above one that was here at least a minute earlier. That can also happen to a message that is already here, when its date turns out to be wrong.

Each message also says the latest time its author's app had seen in anyone else's message, or when their invite was made if there was none. Whoever made the group may have neither. Then a wrong date counts as the earliest time there is, since theirs were the first messages. If someone who had a message wrote more than 7 days before its date, that date is wrong, and what its author had seen is used instead. Someone who wrote from before what the author had seen proves nothing, since their own clock is slow. The date the author gave is still saved, and is shown as before.

A clock that is ahead still puts messages in the wrong place if:

- it is up to 7 days ahead,
- two people's clocks are ahead at once, or
- nobody has answered yet.

An altered app can also avoid the rule by lying about what it has seen. Even then, the order is the same for everyone with the same messages.

An altered app can send two different messages with one ID. Everyone keeps both, so nobody sees a different one from the rest.

### What is new
The window draws a line above the first message you have not read, if you missed it. A message counts as read once it has been on the screen for 2 seconds at the end of the chat, in the window you are using.

- The profile saves the number of the last message you have read. It is never sent, so nobody learns what you have read.
- This goes by when messages arrived, not by their place. Late messages have a notice of their own, and are not counted.
- When you open the window or come back to it, the chat goes to the line.
- The chat follows new messages, but never pushes one you have not seen off the top of the screen. It stops there and draws the line. So a very busy chat stops following. No clock decides any of this, since one that is wrong could then hide messages or move the chat.
- Going to the end yourself counts as reading everything there: by scrolling, with the button, or by sending a message. With the button or by sending, that covers what the window knew of when you pressed it, and only once the end is on the screen.
- If you walk away with the window in front, new messages that fit on the screen still count as read.
- A profile from before this was saved starts with everything read. In the command-line client, `/history` counts as reading everything.

### Channels
Everyone in the group can read and write in every text channel. All of them use the group's own keys. Channels that only some members can read [come later](#restricted-channels-m2b-after-voice).

- The owner and admins make, rename and delete channels. Each change is a signed step in the community log, like a change of members ([decision](decisions/0004-community-log.md#channels)).
- Every group has one channel from the start, called "general" at first. It can be renamed but not deleted. Messages from before there were channels are in it.
- A message says which channel it is in, by an ID that stays the same when the name changes. This is encrypted, so a relay cannot see it. It is also part of the hash that others name the message by. So nobody can move someone else's message, and an altered app that sends one text to two channels has sent two messages.
- Each channel has its own order, "New" line, count of unread messages and late messages.
- A message can say which one it answers, by the hash of that one, and whom it mentions. Each app shows the start of its own copy of the answered message, so nobody can put words in someone else's mouth. If it has no copy in that channel, it says so. An app from before this shows only the text, and the rest after an update.
- Where the text mentions someone, it holds `@` and the first 16 characters of their ID, and each app shows its own name for them there. So what you call someone stays on your PC. A mention counts only if the text has it too, or an altered app could call people to a message that does not say why.
- A link is part of the text too, and is sent as it was typed. The app makes `https://`, `http://` and `www.` addresses clickable, always with the whole address in sight. If the site's name has look-alike letters or is written in an unusual way, it shows the address that the browser would really go to. One with a name before an `@` stays plain text, because that name can look like the site. Nothing is loaded before a click: there are no previews. On a click, the app checks again that it is a website and asks Windows to open it in the person's own browser.
- An emoji is part of the text, like any letter, so every version of the app shows it. Windows draws it, and the list to pick from is part of the app. Which ones someone used last, and their skin tone, are saved in the encrypted profile until the group is deleted. Nobody else is told.
- Anyone can mute a channel for themselves. This is saved in the encrypted profile and nobody else is told.
- A name has 1 to 32 characters. Ones that cannot be seen or that turn text around are not allowed, and neither are more than 3 marks on one letter. Every app must agree on that, so it goes by fixed lists. The app also asks for at least one letter or digit. Two channels cannot get the same name from one app, but two people can each make one at the same moment, and then both stay.
- When a channel is deleted, it disappears for everyone. For 7 days, the owner or an admin can bring it back with its messages, also if it was deleted while the group was split and they never saw it. After that, each app deletes them. An app that has not heard from the owner or an admin lately waits 14 days instead, in case the channel is back and it does not know yet. Each app counts from when it heard of the deletion, so one that was away may still have messages that others have deleted.
- If an admin is demoted just as they make a channel, nobody keeps that channel. What was written in it is shown in the first channel instead, for everyone. If the channel is made after all, its messages go back to it. A channel that an altered app made up is treated the same. But if the last thing anyone did with the channel was to delete it, its messages stay hidden, even if that person was demoted too. Everyone keeps the last steps of a demoted admin for this, [up to 32](decisions/0004-community-log.md#which-headers-are-kept), so they all come to the same answer. Someone who made 32 or more does not count for this.
- A message in a channel that was deleted, and whose messages are gone, is kept hidden in case the channel comes back, and deleted after the same time. An app keeps up to 50 such channels from each person and ignores more.
- Every change to a channel sends each member about 17 KB in a group of four, and more in a larger one. Making many in a row can slow the connection down for a minute or two.
- Every change to a channel changes the group's keys, and apps keep the last 30 old ones. So if more than 30 channels are made in a row, a message that was still on its way comes only once its author's app is online and sends it again.
- Someone who joins sees every channel, but only messages from then on.

### Messages from a newer version
Every new kind of message starts with a label that older apps can read: a short text, and its place in the chat. The ID of its channel comes next, for every kind made from now on. An older app shows that text where the message belongs, and says that an update shows the rest. A new kind that is not for people, such as a request between apps, says that there is nothing to show.

What is inside a post starts with a version number and what kind of thing it is. If an app does not know one of them, it keeps the contents in its encrypted profile, tells the person that they need a newer version, and does not confirm it. After an update, it reads what it kept, except requests that are more than a week old. It keeps up to 8 MiB from each person. It asks for anything beyond that again after an update. Other damaged contents are ignored.

### Changes from a newer version
A step says which version it is. Every version starts with who made it and what it follows, and ends with the hash of its encrypted half. So an app that does not know the rest can still check the signature and where the step goes.

- It keeps such a step, passes it on, and says who made it and that an update is needed. It does the same for steps and messages that come after it. After an update it reads them all.
- Until then the person can read, but not send, invite or change the group, since the app no longer knows for sure who is in it.
- This only counts if the step would win a split, wherever it is in the log. If someone more senior changes the group without it, everyone goes on from there.
- That also undoes the change, which may have been a removal. So the app never does it by itself, and only accepts it from the owner, by removing or demoting whoever made the change.
- Only steps from the owner and admins are kept, up to 200 and 16 MiB from each. After an update, the rest comes from other members. Steps by members are ignored, since a later version may allow some.
- If a kept step turns out to be wrong after an update, the app deletes it, and ignores what builds on it. Older apps may still pass it on, so it does not hang up on them.
- Someone who cannot join because of this is told to update, and not that their invite is wrong.

### Limits
- A message can hold up to 8 KiB of text, and a community up to 256 people and 50 text channels.
- Each person can have 10,000 messages stored on a device in any 7 days. More from them are refused until there is room, and are not used up by that.
- Messages a device cannot read have no known author, so they share one limit of 10,000. Messages from before someone joined, or while they were out, have a separate limit of the same size.
- Refused messages are asked for again once a tenth of that limit is free, since peers then send all of them.
- Messages sent again on request may use at most half of their author's 10,000, so asking for many cannot stop the author's new ones. The rest waits, up to 5,000 for each member, and members take turns.

### Clocks
Joining keys carry dates, but the app ignores them, so they never keep anyone out. An invite's 24 hours are checked against both people's clocks.

If the clock goes back, it may be the clock that is wrong now. New items are dated by the latest time seen so far, and stored dates are corrected only after the clock has stayed back on two days.

If the clock is more than a day past the latest time the app trusts, either the app was closed or the clock is wrong. Until the app knows which, nothing counts as older than it was at that trusted time, so nothing is deleted for its age. When two members connect, each app says what time its PC has. Then:

| Of the members who are connected | The app believes its own clock |
|---|---|
| Most have the same time, give or take a day | At once |
| Most have another time | After seven days |
| None are there | After three days |

Only days on which the app was online for 10 minutes count, so that others have the time to disagree. The next day counts once the clock is 20 hours further. So a clock that jumps again gains one day at most. Someone who is always alone, and opens the app once a week, has old keys deleted the third time.

A clock that went back is never believed at once. It takes two such days, or seven if most have another time. Nobody's clock is ever set from someone else's, and no internet time service is asked.

The desktop app also warns if clocks are more than 10 minutes apart. This never changes what is dated or deleted.

- If at least two connected members have the same time, more than half of those connected do, and they outnumber us and those who agree with us, it says that our PC's clock looks wrong.
- Otherwise, if nobody who is connected has our time, it says so, and names them. With one friend there is no telling who is right.
- If someone who is connected agrees with us, it says nothing, since it is the others who get a warning.
- Each app says its time only when it connects. So if a friend puts their clock right, our warning about it stays until they next connect. Once our PC has slept, what others said before that no longer counts.

## How two members sync
1. The dialler proves who they are, and says which version of the app they have. The listener answers only a past or present member, or someone holding a valid invite, and then proves itself.
2. They swap lists of steps and send what the other lacks, then do the same for encrypted messages.
3. The connection stays open, and new items are passed on as they appear.

If a later version connects in another way, the two apps cannot talk at all. The one that is refused shows who it could not reach, and that one of the two needs an update.

- Anything of a kind that an app does not know is skipped, and the connection stays open. So is a message or the encrypted half of a step that is larger than it takes. Damaged data still ends it, and so does anything over 8 MiB or a step whose readable half is over 1 MiB.
- The list of messages covers the last 4 weeks and at most 200,000. Older ones are still recognised and refused if someone sends them again. The list of steps is sent in full for now.
- A new item goes to everyone connected who may have it, except back to whoever it came from.
- People announce their address when it changes, when someone joins, and [about once a week](#members-who-have-been-away-for-months). Each new address has a later date than the one before, so an old one that arrives late is ignored.
- Each address is also signed, with its date and the step its owner was at. Members save the latest one of everyone in the group and pass it on, so whoever was away gets it from anyone. If an app gets a later one of its own than it knows of, because the profile is an old copy, it announces its address again with a later date still. After doing that three times it waits, 5 minutes at first and longer each time, since the other may be a second PC with the same profile. At most 120 new addresses an hour count from one member. An address is ignored until they have that step, or they could pass it on to someone they do not know was removed.
- If the app cannot save what it needs to before sending, it sends nothing, says so, and keeps trying.
- Each side answers one list at a time, and sends what is missing in small amounts. If more than 32 MB is waiting to go to one peer, the connection ends, and they catch up when they reconnect.

### New addresses after a removal
- When someone is removed, or an admin is demoted, every other member's app moves to a new relay-only endpoint ID and tells only those who stay. So whoever was removed cannot go on seeing who is online. A demotion counts too, since that admin may have let in someone whom the others never hear of. Unused invites lead to the old address, so they are cancelled.
- The app notes at which steps it told its address. If anyone who was in the group at one of those steps or later is out now, on any version of the group, it moves. A profile that was put back from an old copy, or comes from an older version of the app, counts everyone who ever was in the group.
- Everything an app starts itself comes from its newest address, and it never calls anyone who is out of the group, since the caller's address is visible.
- The old address answers until another member has the new one, and 5 seconds longer. That member can then tell the rest.
- Two members can both have moved while they were apart, and then neither knows where the other is. So for 30 days, or until every member has shown that they have the new address, the app goes back to an old one for 2 minutes, at random times every 1 to 2 hours.
- Apps keep a few earlier addresses of each member and try those too, up to four at a time, since someone who put back an old copy of their profile answers there.
- The app that removed someone tells them. If they are not connected, it calls them from an address that is made for this one call: first after a minute, then every 4 to 8 minutes, until they know, for at most 14 days. Someone who is not there sees nothing of that. Once a call is answered, the next is about an hour later, and there are at most 20 of those. Each tries their latest address and an earlier one.
- Someone who was let in just as that admin's change lost to another is out too, though nobody removed them. The app that let them in tells them in the same way.
- Someone who was never told still thinks that they are a member, and finds nobody. Once their app has been without anyone for a week, and was online for 10 minutes on at least three days of it, it says that the others may be offline or that they may have been removed. If the app is not opened every day, that can take a few days longer, until it [believes the clock](#clocks). A new invite to the same group works for them: their app first hears what happened, then they are let back in. If they still are a member, nothing changes.

### Leaving
Only the owner and admins can change who is in the group, so someone who leaves asks for it. An admin's app then takes them out by itself, with a step that says they asked for it ([decision](decisions/0004-community-log.md#leaving)).

- The request is signed. It names the group, the latest step this person knew, the steps that let them in (up to 32 on each side of a split), and the keys of their last 32 requests to be added back. So it counts only for that stay: once they are let in again, nobody can use it a second time. The requests it names are void.
- If someone signs two requests during one stay, every app keeps the same one: the one that names more requests to be added back, then the one that names the later step, then the one that lists more steps. If that is the same too, the hash decides. Otherwise someone with an altered app could send two around, and they would replace each other without end.
- The step that takes them out holds the request, and everyone checks it. So an app that joins later also knows that they left and which requests are void. Apps keep the request from there as well, so it still counts if a split undoes that step.
- Nobody acts on the request before they have the latest step it names. An admin may have removed someone just before they left, and that must not get lost.
- From then on their app sends no messages and takes none. The others send them no messages, names or addresses, and only help them to finish leaving. The list of members shows them as leaving.
- Apps pass the request on like everything else, and each says which ones it has when it connects. So it also gets there if they were offline, or if no admin was. Nobody takes them out until an admin's app hears of it. If an admin leaves, only the owner's app can do it.
- Taking them out changes the group's keys and [everyone's address](#new-addresses-after-a-removal), as with any removal.
- Their app keeps their place in the group until it hears that they are out. Until then it answers its old friends, but no longer invites anyone.
- If a split puts them back in the group, their app signs a new request.
- If a split had left them out when they left, an admin's app would add them again. So their app goes on calling the others until one of them has the request, and apps pass it on for them too. Everyone who may have shared an address with them then moves to a new one.
- Once they are out, their app waits 10 seconds before it deletes what is left. The app that took them out hears meanwhile that they know, and need not call them.
- To come back they need an invite. If they are already out, they join like anyone else. If not, the app that made the invite first checks that it still works. Only then does their app drop the request and ask to be added back with new keys, and it tells that to everyone who still has the old request. The app that made the invite does not take them out for the 5 minutes after that. With an invite that was used or cancelled, they have still left. Only what it says on the connection that carries the invite counts, since there may be an older one.
- If their app is closed after they used an invite and before the step that lets them in comes, it still knows that they chose this. If they had chosen to delete the chat, what is left of the group waits for that step for a day.
- If they deleted the chat and then leave a second time without having been let in between, there is no chat to keep, whatever they choose.
- If another admin's app takes them out at that same moment, because it has only heard that they left, they still get back in by themselves. If anyone removed them with the button, they stay out, whichever version of the group wins. If the inviter's app closes before it could let them in, and they are taken out, they have left after all: what they chose for the chat still holds, and they need another invite. An admin who already knows of that removal can invite them back as usual.
- If someone puts back a copy of their profile from before they left, and they are not out yet, it asks to be added back like any old copy. That undoes the leaving. A copy from while they were leaving goes on leaving.
- The owner cannot leave, since nobody could choose admins any more. Handing the group over [comes later](decisions/0008-named-successor.md).
- An older app ignores the request, and goes on sending to them. Once they are taken out, it says that it needs an update, as with [any newer change](#changes-from-a-newer-version), and can only read until then.

## Invites and contacts
- An invite starts with its version, so an older app can say that it needs an update instead of calling it damaged.
- An invite is single-use, expires after 24 hours, and names the inviter's identity, relay-only endpoint and relay. The inviter's app must be open when it is used.
- The inviter's profile keeps only a fingerprint of the invite and when it expires. They can see which of theirs are unused, and cancel them.
- When someone is removed, each owner's and admin's app cancels all its unused invites as soon as it learns of it, since that person may still have one. Invites made after that still work. An app that is added back, or whose owner is no longer an admin, also cancels its own.
- An app that was closed or asleep may not know of a removal yet. So before it lets anyone in, it hears from every other member what happened, or waits until it has been on a relay for 10 seconds. One member is not enough, since that could be the person who was removed.
- The inviter's app says so if it refuses an invite, and that looks different from an app that is not open. Its profile no longer knows whether the invite was used or cancelled, so there is one message for both. If the invite still works, but the app cannot let anyone in right now, it says that instead.
- If the connection ends after someone was let in but before they knew, they can finish with the same invite until it expires, or with a new one.
- A new person sends the invite secret only after the inviter has proved who they are.
- Each side of a connection signs a secret exported from that connection's TLS session, which ties the person to the connection.
- Contacts are verified by comparing a 60-digit safety number.
- Someone who was removed can be invited back with the same profile. Until their app deletes it, they also get back their history and the safety numbers they checked. They cannot read what was sent while they were out, unless a member missed one of those messages and its author sends it again.
- If the inviter has not heard about a change that outranks theirs, the invite is on the losing side of a split and does not count, so the new person needs another one.

## Storage
- One SQLCipher database per profile, with a random key. It says which version of the format it uses. Windows locks the key to the user's account, and an optional passphrase adds a second lock (Argon2id, 64 MiB).
- A profile from any version of the format since messages have the same order for everyone (28 December 2026) is brought up to date when it opens, one version at a time. Each is one transaction, so if it is cut off or the disk is full, the profile is still a whole one of the version it had reached, and the next start goes on. Once it is done, older apps cannot use it. A profile from a newer version, or from before that, is left unchanged.
- Turning the passphrase on or off, or changing it, also changes the database key. The app closes the profile, copies the database page by page under the new key, reads the copy back to check it, and saves the new key file. From then on only the new passphrase works. The next time the profile opens, which is at once, the copy takes the place of the old database. If the app is stopped before the key file is saved, nothing has changed. If it is stopped after, the next start finishes the job.
- A forgotten passphrase cannot be reset. The desktop app can delete the profile instead, after the person types DELETE. The key files go first, then the database. If that is cut off, the next start goes on with it. Wrong tries never delete anything.
- Requests to leave are saved, one for each person. What someone chose about their own copy of the chat is saved with them, and so are the keys of their own last 32 requests to be added back, and when they last used an invite after leaving.
- Only one app can have a profile, or any copy of it, open at a time on the same PC.
- Group keys and messages change in one transaction, so a crash cannot leave them out of step. Everything one incoming item causes is saved together, and nothing is sent until the keys that encrypted it are saved.
- If something that arrives cannot be saved, as on a full disk, the connection ends without confirming it, so it is asked for again. The desktop app says so, and tries every few seconds whether it can save again.
- Deleted rows are overwritten. An SSD may still keep old encrypted copies.
- 7 to 14 days after an app learns that its person was removed, it deletes the messages, members, contacts and keys of that group. It keeps the identity, the settings, the counts that stop a key from being used twice, and a list of which messages it deleted. If they are let back in before that, or the removal is undone, nothing is deleted. It waits so that a removal by mistake, or by a bad admin, does not cost anyone their history.
- The app has to be running for that. It first hears from someone still in the group, in case they were let back in while it was closed or the PC was asleep. If it hears from nobody for 10 minutes, or only a newer version can read what happened, it waits until 14 days have passed. That is usual, since they no longer know where anyone is. Someone who does not open the app every day keeps the chat until the third day on which it was online after that break, since nobody can [confirm their clock](#clocks).
- If a removal is undone only after that, the others see them as a member, but their app no longer knows the group. Any invite to it, even a used one, lets their app hear that they are a member. It then asks to be added back, which an admin's app does by itself.
- Someone who comes back after the deletion is like a new member. Their app does not ask for what was sent before that. A message that they had and deleted stays gone, also if its author sends it again for someone else, which goes to everyone in the group. Their app takes the key for it, tells the author that it came, and shows nothing. A message that had never reached them can still come.
- For that, the app remembers which messages it deleted, in the encrypted profile: one hash for each, with no text, author, date or group. The hash cannot be turned back into the message, since each message has a random number in it. The list stays when they join another group, and goes only with the profile. It only has what was deleted since the update that brought it.

### Noticing an old copy
Message keys must never be used twice, which an old copy of a profile could do.

- The profile counts everything it encrypts. The same count is kept outside its folder, in the Windows registry, and is saved before anything is sent.
- A profile that is behind its count was replaced with an older copy. It can still be read, but cannot send or change the group. It discards its unused joining keys and asks an admin to add it back with fresh ones, as after a split. That request is signed and goes into the log with the change, so nobody can be added back who did not ask ([decision](decisions/0004-community-log.md)).
- The count starts at a random number and its name is a hash made from the secret key, so the registry does not show whose profile it is. Deleting a profile keeps its count, or an older copy could be put back without anyone noticing. Someone who reads it repeatedly could see how often the profile sends.

### Backups and moving to another PC
A backup is one file. The app writes it where the person chooses, and never sends it anywhere ([decision](decisions/0006-backup-and-recovery.md)).

- It is a copy of the database, encrypted with SQLCipher and a new random key. That key and a hash of the copy are at the start of the file, locked with the passphrase (Argon2id, 64 MiB, and XChaCha20-Poly1305). So it opens on any PC and with no Windows account.
- It has the identity key, the community log, contacts and who is verified, nicknames, everyone's names and pictures, messages, which messages were deleted with a chat, and settings. It also has which messages still wait for a friend, and when the person and the others were last there. So a profile made from an old backup goes on sending those, and says if messages are missing. It has no keys of the group, no unused joining keys, and no invites. What goes in is named in a list, so that what is added later stays out until someone decides.
- A new file first has `.part` behind its name. It gets its real name only after the app has read it back and found it whole, so a failed backup never damages an earlier one. The app makes the copy first and writes the file after that, so messages still arrive while it writes to a slow drive. Only for a move does everything wait.
- It is refused if the passphrase is wrong, if anything in it was changed or is missing, if anything is behind it, or if it is from a newer version of the app. The app checks all of that before it asks anything else. Restoring makes a new profile with a new key, only where there is none yet. If that is cut off, there still is none. An open profile that was never in a group makes way for a backup, but only after the file was found good.
- Saving one also saves the count [that notices an old copy](#noticing-an-old-copy), since messages that wait to be sent leave the PC with the file.

**Which copy counts.** Everyone's log says how often each member has moved.

- A restored profile asks an owner or admin to add it back with fresh keys, as [an old copy](#noticing-an-old-copy) does. Its signed request also has a move number, one higher than the log had when the backup was saved, and a random ID for this copy. The backup also names the copies that came before it, so the restored one knows which ones it may take the place of.
- The step that adds it back says both. Everyone checks that the member signed them and that the number is exactly one higher than before. So of two copies from one backup, the first that is let in counts, and the other stops.
- A copy that learns that another one counts stops. It disconnects, sends nothing, answers nobody, and says that the profile has moved. Its messages can still be read on that PC. "Use this PC instead" asks for the next number, and then the other one stops. Using a new invite on that PC means the same. It never does that by itself, also not if a split is repaired.
- "Move to another PC" saves a backup, and then stops this copy before the other one exists. "Use this PC again" undoes that, and this copy goes on at once. It also has the group note, as a step of its own, that this copy stays. That uses up the next number, so whoever has the file can no longer use what it asked for before. An owner or admin writes that step themselves, and for anyone else an admin's app does. Nobody gets new keys for it, and nobody is told that someone moved.
- A restored profile has a new address, as the other copy may still answer at the old one.
- A backup also says that someone is [leaving](#leaving) or coming back, and who else has asked to leave. A profile made from it goes on with that. One from before they left undoes the leaving, like any old copy. If they are out of the group by then, it stays out and needs an invite, as they would.
- A copy that was replaced cannot leave the group, since that is up to the copy that counts. If it had left before that, "Use this PC instead" takes the leaving back.
- Everyone sees in their window that someone moved, until they click it away. The log says nothing about the PC, and nothing about an IP address. Someone who joins later is not told of earlier moves.
- An owner who has no admin, or only admins who have asked to leave, cannot move, because nobody could let them back in. They can save a backup, with a warning in red. If they use one all the same, the app says that only an admin can let them in, and that the group has no admin who is staying.

## Desktop app

### Making and joining a group
- Joining can be stopped, but the friend's app may already have let them in. Then the others see them as a member, and joining again finishes it.
- Making a group asks once more first, in case someone meant to join one.
- An invite is copied for you. Windows is told to keep it out of its clipboard history and not to send it to your other devices. Its text never goes to the page inside the window, and is forgotten once you click Done.
- Unused invites are listed with when they end and a button to cancel each. If they were cancelled because the group changed, the window says so.
- Everyone sees who joined and who invited them. If a split was repaired by adding someone back, the app cannot tell for certain, and names nobody.
- Someone who was removed no longer sees the chat or the members. They get the page for joining or making a group, which says between which two dates the chat will be deleted, with a button to delete it now. To make or join another group, they have to delete it first.

### Leaving or deleting a group
- At the end of the settings, everyone but the owner can leave the group. It asks first, says that coming back takes a new invite, and lets them keep the chat or delete it.
- Afterwards the settings close. If they kept the chat, it says that they left, whether anyone has heard yet, and whether they are out. Otherwise the page for joining or making a group says so. For an admin it says that only the owner's app can take them out.
- A chat they kept can be read there, but nothing can be written. It stays until they delete it, or join or make a different group. If they come back to the same group, it goes on. The page for joining stays until they can write again. If they chose to delete it, the messages are gone at once, and the rest once they are out. Messages that are gone stay gone if they come back to the group later.
- The owner is told that handing the group over comes later. While they are alone in the group, as when it was made by mistake, they can delete it instead. That asks first and cannot be undone. The same goes for an owner whose app has the [wrong keys](#groups). Their friends then have to leave the old group and delete what is left of it before they can join another.
- Someone who leaves a group whose owner has deleted it can never be taken out. They can delete what is left at any time, and are warned if nobody has heard yet.

### Channels in the window
- The channels are on the left, each with how many messages are unread. The owner and admins also get a button to make one, and a menu beside each to rename or delete it. Deleting asks first.
- What someone was writing stays in its channel while they are in another. If a message could not be sent, its channel says "Not sent", and closing the window asks first and goes there.
- If the channel on the screen is deleted, the window goes to the first one and says so.
- Channels are in the order they were made. They cannot be moved yet.

### Names
There are no accounts: a person is their identity key. Each person chooses what they want to be called.

- A name is signed by its owner for one group, with the date they chose it, and only the latest counts. So nobody can change someone's name, make one up, or bring it from another group.
- Like addresses, names go only to members, over the encrypted connections between their apps. When two apps connect, each says how new the names are that it has, and gets newer ones, also those of people who are away. A name also says which step its owner was at. An app that does not have that step yet waits with the name, or it could pass it on to someone who was removed. An older app ignores all this and shows IDs.
- An app takes at most 30 new names an hour from each person. If more came, it asks again once the hour is over.
- A name has the same rules as that of a channel: 1 to 32 characters, with a letter or digit, and nothing that cannot be seen or that turns text around.
- Someone's latest name is also shown beside their old messages, and stays there after they leave. It is deleted with the group. Your own stays in your profile, for the next group. If you put back an old copy of the profile, the name you chose after that copy comes back from the others, unless you have chosen another since. Your app then gives that one a later date than any name from before the group let you back in, at most three times, so that two copies of one profile do not go on for ever.
- A private nickname that you set for someone replaces their name on your screen. It is saved in the encrypted profile and never sent. The member list still shows what they call themselves. It also lists those who left, if you still have messages from them or they invited someone who is still there, so that you can give them one too.
- Names are not unique, and a name never proves who someone is. If two look alike, such as the same letters from another alphabet, both are shown with the start of their ID. The same goes for a name that looks like yours, like "You" or like an ID. What looks alike goes by the [lists of the Unicode standard](https://www.unicode.org/reports/tr39/), and capitals, accents, spaces and signs do not count.
- The member list shows whose safety number was not checked.

### Pictures
Each person can choose a picture, which shows beside their name and their messages. Without one, they have the first letter of their name.

- It comes from a JPG, PNG or WebP file on the person's own PC, of up to 25 MB, 30,000 dots wide or high, and 110 million dots in all. It is never loaded from a web address. If the file moves, only its first image is used. The person chooses which part shows.
- The app draws that part again as a JPEG of 256 by 256 dots and at most 64 KB, and lowers the quality until it fits. Only what can be seen is in the copy, so hidden details like the place where a photo was taken are left out. If the file says what it means by each colour, as many phones do, the copy has the usual colours that look the same. The file itself is not changed.
- A picture is signed and dated, and goes to members in the same way as a [name](#names). What is said there about dates, steps, leaving and old copies of a profile is the same here. Taking a picture away is a change like any other, and those who get that delete the picture. Someone who leaves and deletes the chat deletes everyone else's pictures with it.
- When two apps connect, each says how new the pictures are that it has, and gets only newer ones. An app takes at most 10 new ones an hour from each person. If more came, or the person took theirs away after that, it asks again once the hour is over. An older app ignores them all and shows letters.
- A picture from someone else may have been made to do harm. An app takes only a whole JPEG of exactly that size and no more than 64 KB, of the simple kind that our own app writes, with nothing else in it or behind it. It checks that before it saves the picture or passes it on. What reaches the window is never the file that was sent, but what our own app drew from it. The parts that read pictures are written in Rust, and [damaged pictures are tried on them](../fuzz).
- A picture never proves who someone is, since anyone can copy one. Nobody can take away someone else's.
- Notifications do not have pictures, since Windows would keep a copy outside the encrypted profile.

### Safety numbers
- A safety number is 60 digits, made from the identities of two people, so both see the same. If someone were posing as either of them, the digits would differ. They compare them in person or on a call, not in the chat.
- The number is in the menu beside someone's name. "They match" is saved in the encrypted profile and can be taken back. Nobody is told, so each of the two has to do it.
- When the app saves that, the page also says which digits it showed. So a check can only count for the person whose number was on the screen.
- Above the chat, the window says "All codes checked", or how many are left. Clicking that goes to the number, or to a list if several are left.
- A new identity has a new number, so it starts unchecked. Someone who is invited back with the same profile stays checked.

### Before the group is changed
If two people change the group without knowing of each other, it splits and has to be repaired ([decision](decisions/0004-community-log.md)). To make that rarer, the desktop app looks at who is there first:

| Since the app was opened or the PC slept | Removing people, choosing admins, changing channels |
|---|---|
| No other member is connected now, or none of them has sent their list of steps yet | Not possible |
| The same, and [nobody has answered for over a week](#new-addresses-after-a-removal) | Possible, after a warning. They may never come back |
| Members are connected, but neither the owner nor another admin has been there | Possible, after a warning |
| The owner or another admin has been there | Possible |

- Someone who is alone in the group can always change it.
- This is only for what a person clicks. Letting in someone with an invite, adding someone back after a split and repairs go on as before. So a friend can join while only the inviter is online.
- It cannot stop every split. Two people can still change the group at the same moment, or while each is connected to different friends. An altered app, or the command-line client, does not ask.
- Once someone is removed or is no longer an admin, the window lists whom they had let in, if those are still in the group. If someone was added on two versions of the group, it cannot tell for certain who let them in, and says so. An admin could do that on purpose.

### Where the window opens
- The window opens on the monitor, at the place and with the size it was left with, wherever the mouse is. If it was maximised, it opens maximised, and goes back to its earlier size and place afterwards.
- This is saved in the encrypted profile about a second after the window stops moving, and when the app quits. So each profile has its own place.
- If that monitor is gone, the window opens fully in sight on another one, at the size it seemed to have. What was saved stays until the person moves the window, so it goes back once the monitor does. A move that Windows makes because a monitor was turned off is not saved.
- A minimised window counts as being where it was last seen.
- Before a profile with a passphrase is open, the app cannot know its place. So a small window opens in the middle of the main monitor and asks for the passphrase. Once that is right, it becomes the whole window, where it was left. It stays behind another window if the person is using that one by then. A new user is asked in the same small window whether they want a passphrase. Closing it quits the app.

### How it looks
- The colours follow Windows, or are always light or always dark. Behind the chat are the dunes, which can be made dimmer, or a plain colour. The list of members can be hidden.
- These choices are saved in the encrypted profile. So the small window that asks for a passphrase always follows Windows.

### Starting with Windows
- A setting starts the app when the person signs in to Windows. It is off at first. The app then starts by the clock, without a window. If the profile has a passphrase, the small window asks for it first. If the app cannot start, the window opens and says why. If it is already running, nothing happens, and if the folder has no profile any more, it ends at once.
- The window opens where it was left, going by the monitors that are there when the person opens it.
- Windows keeps this in the registry, in its own list of programs to start (`Software\Microsoft\Windows\CurrentVersion\Run`). The entry holds where the app and the profile folder are, and each profile has its own. If the app was moved, the entry is corrected the next time the profile opens.
- If someone turned it off in Windows' own settings, the app shows it as off and leaves it that way.
- Turning it off removes the entry. Deleting the profile folder by hand does not.

### Closing and notifications
- Once the profile is open, the X hides the window and the app keeps running by the clock. The first time, the app says so. A setting makes the X quit instead. If there is no icon by the clock, the X always quits.
- A notification comes for a new message when the person is not looking at the chat. Notifications and their sound are on at first, and can be turned off. If turning them on or off from the icon by the clock cannot be saved, or takes longer than 5 seconds, the window opens and says so.
- A notification names the channel, and clicking it opens that one. What comes in another channel than the one on the screen also counts as unseen.
- If a message mentions or answers the person, the notification says so, and keeps saying it while more messages come. In a muted channel, only those messages have a notification and count on the taskbar.
- At first they show who wrote and where, or how many messages there are if several are unread. A person can choose to show less, or the message too. An invite is never shown.
- The notification is taken away once the chat is read. These settings are saved in the encrypted profile.
- Windows needs the app's name and icon for them. So the registry holds the path to an icon in the folder of the profile that was opened last, and keeps it after the app quits.

# Part 2: planned

**Nothing in this part is built**, though it sometimes mentions what works today. Numbers are proposals.

## Desktop app (M2a)

[Part 1](#desktop-app) describes what the window does today. Still to come:

- For the Linux version, desktops that use Wayland still need work. They do not let an app choose its place, and our window would grow a little each time it opens.

### How long messages are kept
- Friends carry messages for 7 days for someone who is away, as they do today.
- Each PC will delete readable text history after 60 days. This comes once direct connections and voice work. Until then it is kept for good.
- Files and GIFs will be deleted after 7 days (M5). Only the app's own copies: whatever someone saved to a folder of their own is never touched.
- Only the owner will be able to change these times, for the whole group. They may change after testing.
- A modified app could keep everything for longer.

### Profiles and versions
- The app tells people when a friend's app is older or newer than theirs. Apps already tell each other.
- Message contents, saved profiles, steps, connections and invites already say which version they are. Everything signed, saved or sent will say which version and encryption it uses, so the group can move to stronger encryption later. It can never move back to weaker.

## Direct connections (M3)
- Each app gets a second endpoint, **direct**, with an unrelated key. Its ID is given only to verified contacts, inside an encrypted message.
- Two people connect directly only if both have verified each other, neither has chosen "Always use a relay", and their networks allow it.
- The app shows, for each person, whether the connection is direct, through a relay, or down. It reports the path in use now, not the one it hoped for. It never shows or logs IP addresses.
- In a call, apps tell each other how well they are connected to everyone else in it, so people can see where a problem is. This goes only to people in the call, encrypted, and is never saved.
- A goal is for verified friends to reconnect when no relay works. Someone new will still need a relay to join ([decision](decisions/0010-relays-and-ip-addresses.md)).

```mermaid
flowchart TD
    M["Meet through a relay"] --> V{"Have both verified each other?"}
    V -->|No| R["Stay on the relay"]
    V -->|Yes| P{"Does either always use a relay?"}
    P -->|Yes| R
    P -->|No| A{"Do their networks allow a direct path?"}
    A -->|No| R
    A -->|Yes| D["Move to a direct connection"]
    D -->|It fails| R
```

## Voice (M3)
- Opus, 48 kHz, constant bitrate, 6 to 510 kbps per channel. The part that knows about Opus can be replaced ([decision](decisions/0011-replaceable-voice-codec.md)).
- 20 ms frames, or 10 ms where a 20 ms frame would not fit in a datagram.
- One frame per QUIC datagram, encrypted with SFrame using keys from the MLS exporter.
- Packets keep the same size and pace while someone is quiet or muted, so their size and timing should not show when someone talks. They still show that a call is happening, and for how long.
- Up to 15 people can be in a call. The owner and admins choose the bitrate for each channel, and it is the same for everyone in it, however many there are. The suggested voice default is 96 to 128 kbps.
- The app never lowers the bitrate because someone's connection is slow. It may tell that person that their connection is poor.
- Speech is mono. Music and shared PC sound are stereo. They are separate streams with their own bitrates, mixed on each listener's PC.
- Deafening also mutes the microphone, and everyone in the call sees who is muted or deafened. A deafened person's app still receives the others' voices without playing them, or a relay could see when someone deafens.
- Optional noise suppression on the speaker's own PC, before encoding and encryption. Never applied to music or bots.

## Restricted channels (M2b, after voice)
Each has its own MLS group, so other members cannot decrypt it ([decision](decisions/0007-restricted-channels.md)).

## Carried direct messages
Optional. A mutual friend can carry a sealed direct message. They are padded to fixed sizes, limited in number and size, and deleted after 7 days.

## Files (M5)
- Up to 100 MB per file, any type. Community admins can change the limit. Up to 25 MB through a relay.
- Each file has its own random key, sent inside an encrypted message. Chunks are checked for tampering, and transfers can resume.
- Members who have chunks share them with others. Voice always gets bandwidth first.
- Hidden details such as GPS location are removed from images before sending.
- Only images up to 10 MB from verified contacts download automatically.
- Files never open or unpack automatically. Downloads are marked as coming from the internet so Windows can check them.

## Screen sharing (M6)
- Quality: 1080p, 1440p or 4K at 30 or 60 fps, or 720p at 60 fps. The default is 1080p60. Quality is never raised above the source.
- Hardware encoding only at 1440p and above. The app picks the first of AV1, H.265 and H.264 that the sharer can encode and every viewer can decode in hardware. H.264 is always available as the last choice.
- H.265 uses only the support in Windows and the graphics card. The app never bundles its own H.265 software.
- Video goes only to members who choose to watch.
- Viewers with spare upload may forward the stream. Members share the media keys, so encryption alone would let a forwarder alter frames. Forwarded video must also carry proof that it came from the sharer. Forwarding stays off until that is built and tested.
- The app measures upload, suggests a quality and lowers it under strain. Voice always gets bandwidth first.
- The sharer picks **smooth** (protects frame rate) or **sharp** (protects detail).
- Viewers reached through a relay get at most 1080p30.
- Sharing always needs a deliberate choice of window or screen, and shows a visible indicator while active.

Estimated H.264 upload per viewer, to be replaced by measurements in M6:

| | 30 fps | 60 fps |
|---|---|---|
| 720p | Not offered | 5 Mbps |
| 1080p | 5 Mbps | 8 Mbps |
| 1440p | 9 Mbps | 15 Mbps |
| 4K | 20 Mbps | 35 Mbps |

## After M6
**Mailbox node.** An optional small always-on computer that holds only sealed items. No feature may depend on one ([decision](decisions/0003-member-carried-delivery.md)).

**Bots**
- A bot is a separate program that connects to a local interface, so it can use any language.
- An admin adds and removes it. It is always shown as a bot.
- It never joins the MLS group. It receives only commands that start with its prefix, such as `!play`.
- It may send audio to a voice channel. It cannot listen unless an admin allows it.

## Open questions
- How to sign forwarded video cheaply, for example one signature covering a short run of frames.
- How a bot's audio is encrypted for listeners without giving it the group's media keys.
