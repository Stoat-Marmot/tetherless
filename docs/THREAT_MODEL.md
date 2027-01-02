# Threat model

Status: draft. Review at every milestone.

## What we protect
Message content, identity and storage keys, and members' IP addresses from other members.

Voice, files, screen sharing and direct connections are planned, not built. Rows marked **planned** describe how they should be protected.

## Who can see what today

| | Messages | Your IP address | Who talks to whom, and when |
|---|---|---|---|
| **Members of the group** | Yes, those sent while they were in it, and some sent again later | No | Yes |
| **The relay** (run by n0) | No | Yes | It sees which apps connect, when, and roughly how much they send. Not names or group names |
| **Your internet provider** | No | Yes | It sees that you use the relay, when, and roughly how much |
| **GitHub** | No | Only if you visit or download from it | No |
| **Microsoft** (desktop window only) | No, unless Windows sends a crash report. We have not checked that yet | Yes, when WebView2 contacts it | No. It can tell that your Windows account opened something that uses WebView2 |

From M3, verified contacts you connect to directly will see your IP address too.

## Adversaries

| Adversary | Can do | Defence | Remaining risk |
|---|---|---|---|
| Network observer | Record all traffic, decrypt later with a quantum computer | Hybrid ML-KEM + X25519 on every connection and in MLS | Sees endpoints, timing and volume. Peer IDs still use Ed25519, so a future quantum computer could pretend to be a peer, but is not expected to be able to forge group messages |
| Relay operator | See connected IPs, timing, volume; drop traffic | Content encrypted end to end | Learns who talks to whom through it |
| Member carrying a message | Delay or drop it | Sender's signature and encryption stay in place; several members can carry the same message | Learns some metadata. Carried direct messages (**planned**) would also show who they are for |
| **Planned:** viewer forwarding a stream | Alter or drop video, because members share the media keys | Sharer's signature on forwarded video, required before forwarding is enabled | Can still drop frames |
| Someone who takes over the GitHub account | Publish a harmful update | None yet. **Planned (M4):** releases need a signature from a key kept off GitHub | Until then, whoever controls the account can change the code. After that, whoever holds the key can ship anything |
| **Planned:** mailbox operator (optional) | Store, delay or drop ciphertext | End-to-end encryption; gaps are detectable | Learns metadata; can deny service |
| Unverified member | Read the groups they are in | Everyone is on relay-only connections today, which hide your IP | Can copy anything sent to them |
| **Planned:** bot, or whoever hosts it | Misuse what it receives | Never holds group keys; receives only commands; cannot listen by default | Sees who sent each command |
| Removed member | Try to keep reading | Keys and everyone's addresses change on removal. Their app hides the chat at once, and deletes it after 7 to 14 days, or later if it is seldom open | An altered app, or a copy made earlier, keeps everything already received |
| Malicious peer | Send malformed or excessive data | Size limits, fuzzing, Rust, quotas | Undiscovered bugs |
| Stolen device | Read local storage | Encrypted database, optional passphrase | On an unlocked PC, only the passphrase helps, and only while Tetherless is not running. By the clock counts as running. Older copies of a profile still open the way they did when they were made |

## Intended use
One group of friends, not a public service. No independent audit has been arranged, so the app stays labelled experimental.

## Not protected against
- Malware on a member's device.
- An observer who can correlate traffic timing across the network. This is not Tor.
- From M3, verified contacts learning your IP address. That is the trade for lower delay. A setting to always use a relay will avoid it.

## Known weaknesses
- A passphrase protects a profile only from when it was set. Older copies of the profile folder still open the way they did when they were made, and a backup file opens with the passphrase it was saved with. The app deletes the old key file and database, but an SSD can keep traces of them for a while. An old key does not open the new database.
- If the owner forgets their passphrase, the group has no owner for good. The desktop app warns about that before an owner sets one, and before someone who has one makes a group. The command-line client does not.
- An old copy of a profile is not noticed if the registry was restored along with it, as when a whole PC is rolled back to an earlier image, or if its registry entry was deleted. It could then use message keys twice.
- Windows saves the registry a few seconds late, so a power cut can lose the newest marks. If nothing is restored, that is harmless: the profile is ahead of its mark, and the mark is corrected. An old copy made in those seconds would not be noticed if it were restored.
- If someone copies a whole profile and can unlock it, nobody is warned that it is in use in two places. Warnings and a way to replace a stolen profile are planned ([decision](decisions/0009-stolen-profiles-and-moving.md)).
- Losing a profile that has no backup loses the identity, and if it was the owner's, nobody can change the admin list again. The app suggests a backup when someone makes a group. A named successor is planned ([decision](decisions/0008-named-successor.md)).
- Anyone who has a backup file and its passphrase can be that person in the group, and read everything up to when it was saved. Everyone sees that the profile moved, and the real owner's app stops and says so. They can take it back, and so can the thief, until someone removes them. Replacing a stolen profile is planned ([decision](decisions/0009-stolen-profiles-and-moving.md)).
- Nothing reaches a backup file that was already saved. It keeps messages of a channel that was deleted later, and of a group that its owner was removed from.
- An owner who uses a backup needs an admin to let them back in. If there is none, they can only read, and nobody can change the group any more. The app stops them from moving then, and warns in red before they save a backup.
- After a restore, what others wrote after the backup comes back only if members still carry it. What the person wrote themselves after it may not come back to them, though their friends still have it. What someone wrote with the old copy on the losing side of a split may never reach everyone, since only that copy could send it again and it has stopped.
- Someone who moves back and forth may wait, since an admin's app adds the same person back at most about once a day if they keep asking. The first few times are faster.
- An old copy with an altered app does not have to stop. It gets no new messages, because it has no keys of the group after the move, but can ask to be added back. The log shows that.
- Every connection depends on the public relays of one company. If they stopped, nobody could connect ([decision](decisions/0010-relays-and-ip-addresses.md)).
- An owner whose profile was replaced with an old copy needs another admin to add them back. If the group was split at the time, that admin may be on the losing side and need adding back too. Then neither can return, and nobody can add or remove anyone. Someone that admin had just added is left out too.
- A member can give a message a false time, and so choose where it goes, though never above what it names. If it is in the future, later messages are ordered mostly by what their authors had seen, and less by time. That can last until that date. An honest app whose clock is more than 7 days ahead is mostly corrected once someone answers ([which cases are not](PROTOCOL.md#message-order)), but an altered app can avoid that. With a false answer, or an honest one from a clock more than 7 days slow, a member can also move someone's message up, but not above what its author had seen. Everyone with the same messages sees the same order. By holding back a message that others follow, a member can make apps rearrange a long chat, which takes time. Removing them stops new ones, but what they already sent stays where it is.
- An admin with an altered app can claim that a step is from a newer version. Everyone can then only read until the owner removes or demotes them. If the owner does it, nobody can go on from there. If it happens while the owner waits to be added back after an old copy of their profile, nobody can until the app is updated. Each admin can also fill 16 MiB of everyone's profile with such steps.
- If a newer app removes someone in a way that an older app does not understand, the older app goes on passing messages and steps to them until it is updated. They cannot read what was encrypted after their removal, but can see that it was sent. If the owner undoes a change their app does not understand, a removal in it is undone too. The app warns about that first.
- Only the owner can remove an admin. While the owner is away, a bad admin can go on removing ordinary members. They cannot lock out another admin or the owner who did not ask to be added back. But with an altered app they can cause a split, so that someone has to ask, and then spoil their return again and again. It ends when the owner removes or demotes them. An owner who is waiting to be added back after an old copy of their profile was put back cannot do that, so such an admin can keep them out for good.
- If a fault in the app ever leaves one PC with keys for other people than the member list says, that app stops sending and gets fresh keys from the owner's or an admin's app. If it is the owner's and the group has no admin, or none who is ever online again, nobody can give it any. They can then only delete the group from their PC and make a new one. Until the owner's app has fresh keys, they are in the same position as one who waits after an old copy of their profile.
- Every name that a channel ever had stays in the group's log. People who join later can find old names there with an altered app, also of deleted channels.
- Everyone in the group can read every channel. An altered app can also show and keep the messages of a deleted one.
- An admin can delete any channel but the first. If nobody brings it back within 7 days, everyone's app deletes its messages. So a bad admin can cost the group those while the others are away.
- A member with an altered app can go on writing in up to 50 channels that were deleted long ago. Nobody sees those messages, and they are deleted after 7 to 14 days. Until then they count towards that person's usual limit.
- Anyone can choose any name, also someone else's. The app marks names that look alike, but it goes by lists, and no list has everything. Only comparing safety numbers shows who someone is, and the window says how many are left to compare. Nobody can take a bad name away from a member, except by giving them a private nickname. That also works for someone who left and wrote something or invited someone who is still here, since their name stays beside that.
- If someone's clock was ahead when they chose a name, and they then put back an older copy of their profile, a name that they choose next can be replaced by the earlier one. That only happens if the app cannot tell that the copy is old, for example if they sent nothing since making it. If they put back a second copy before the group let them in again, an earlier name can win too.
- Anyone can choose any picture too, also the one that someone else has. The app does not compare pictures, and nobody can take a bad one away from a member, except by removing them from the group.
- Members can keep the names and pictures that someone had before. Someone who joins later only gets the latest from an honest app.
- Any member can mention or answer you, and that gets through even if you muted the channel. There is no way yet to mute a person. An admin can remove them.
- A member can send a link to a harmful site, or one made for a single person to see if and when they open it. Nothing is loaded before a click, and the app does not ask first. After a click, the site sees their IP address as with any link, and their browser may keep the address in its history, outside the encrypted profile.
- If an admin is demoted just as they make a channel, that channel is gone. What was written in it moves to the first channel, and does not say where it came from. If it was also deleted before that, its messages stay hidden and are deleted.
- Someone who was demoted or removed can still sign up to 32 old-dated steps that the others keep. Those do not change who is in the group or what they can read. But they can say that a channel which was lost in this way had been deleted. What was written in it is then hidden, and deleted after 7 to 14 days. They can also name a stranger as someone they let in. Apps then answer that person's calls, so a stranger who was also given someone's address can see when they are online, and the steps of the group up to there. They cannot read messages.
- A message that waited because nobody was there can be read by everyone who is in the group when it goes out, also by someone who joined after it was written. The same goes for someone who was removed and let back in: if nobody else was there to get what was written meanwhile, they get it once they are back.
- Each app signs its address again about once a week, and members pass that on. So everyone in the group can tell roughly in which week someone last had the app open, even if they were never online together. Someone who was removed gets no new ones. Relays cannot read them.
- A member with an altered app can name messages that never existed, so that someone who was away is told that messages are missing. Nothing else happens, and the notice can be closed.
- A member with an altered app, or a wrong clock, can give themselves any date. The others then ask about them too late, or never. Nobody can make someone else look away for longer, except by not passing on their dates. The app only ever asks, and a person decides.
- Members learn which version of the app each other uses, and what time its PC has, when they connect. They do not learn the time zone.
- A relay can make it look as if a friend's app needs an update to connect. It could also just not connect them.
- What a removed person's app deletes is only a courtesy. An altered app can ignore it, and an app that stays offline never hears of the removal. Until then the chat is only hidden, so someone technical can still read it.
- Someone who leaves is still in the group until an admin's app takes them out, or the owner's if they were an admin. Until then honest apps send them nothing, but the group's keys have not changed, so a member with an altered app could still pass messages on to them. Theirs could also keep the chat after they chose to delete it.
- After someone deletes a chat, their profile keeps one hash for each message that was in it, so that those stay gone if they come back. Someone who can open the profile sees how many there were. If they also have one of the messages from another member's PC, they can tell that it was there. They cannot read it from the hash.
- Starting with Windows leaves an entry in the registry that says where the app and the profile folder are, outside the encrypted profile. That can include the Windows user name. It does not say who the person is in the group.
- A bad admin who removes ordinary members while the owner is away for more than 7 days can cost them their history. Those members can be invited back, but what their apps deleted is gone.
- After a removal, everyone else's address changes, so a removed person's altered app cannot go on seeing who is online. Some gaps are left:
  - A member's old address answers until their app has heard of the removal and another member has the new address. A member who is on an older version of the app does not change theirs at all.
  - For up to 30 days, an app answers at its old address for 2 minutes every hour or two while some member has not shown that they have the new one. Otherwise two members who were apart could lose each other for good.
  - The app that removed them calls them until they know. An altered app can answer and act as if it does not, up to 20 times. Each of those calls shows that this person is online, but not where.
  - A member who stays can tell them any new address.
  - Someone with an unused invite knows the inviter's address until it next changes.
  - The relay company sees the old and the new address connect from the same IP address.
- Only the app that removed someone, or let them in on a version of the group that lost, tells them. If it does not reach them within 14 days, their app goes on looking for the others. After a week without anyone, it says that they may have been removed, but it cannot know. A new invite to the group helps. The same goes for someone who was never in the group before, and was let in by an admin who was removed at that moment and then deleted the chat.
- If one profile runs on two PCs, each has its own address after a removal, and the others mostly find only one of them.
- A member can fill 8 MiB of everyone's profile with contents that claim to be from a newer version. An update does not remove what it cannot read either.
- A PC clock that is wrong by up to a day makes things get deleted that much too early or too late. One that is further ahead can still delete undelivered messages, old keys and what was waiting to be deleted early, if it stays wrong on three days on which the app is online and nobody is connected, or on seven although others disagree, or if most of those connected have the same wrong time. If only one member is connected, their word is enough. An altered app can also send our own time back to us, and so confirm a wrong clock. One that stays far behind can too, once it is corrected ([how clocks are checked](PROTOCOL.md#clocks)).
- Members with altered apps can also cause a false warning that our clock is wrong, or hide a true one. Nothing else depends on that warning.
- Members with altered apps who are the only ones connected can say that our clock is wrong. Old keys are then kept until the app was online on seven days.
- Old group keys are kept for 7 days after they are replaced, or longer if the app is closed or [does not trust the PC's clock](PROTOCOL.md#clocks), up to the last 30 epochs, so members can recover from splits. This weakens forward secrecy.
- Peer IDs are Ed25519. A future quantum attacker could impersonate a peer at the transport layer, but is not expected to be able to forge group messages, which use ML-DSA-44.
- The desktop app, which is still being built, draws its window with Microsoft's WebView2. The app blocks its web traffic, crash reports and usage reports. But now and then, when a window opens, WebView2 asks Microsoft for the name and picture of the account signed in to Windows. So Microsoft can tell that this account opened something that uses WebView2.
- The encrypted profile uses a version of SQLCipher with a known bug (CVE-2026-119375). Someone who can put a crafted `profile.db-wal` file beside a profile could use it to expose leftover memory. The app refuses to open a profile that has such a file. We will move to the fixed version once the encryption library's storage works with it.
- An invite is copied to the clipboard, where any program on that PC can read it until something else is copied. The desktop app keeps it out of Windows's clipboard history. The command-line client only prints it, so copying it there does not. Whoever uses an invite first gets in, so check that the person who joined is the one you invited.
- An inviter's app that was closed gives other members only 10 seconds to say that someone was removed. If nobody who knows is there, an invite that the removed person was given still works, until 24 hours after it was made.
- If the desktop app crashes or is forced to close, a crash report that may hold chat text can stay on the disk, unencrypted, until the app next opens that profile.
- Windows keeps the contents of notifications in a file of its own, outside the encrypted profile. Usually ours say who wrote and in which channel, and whether they mentioned or answered you, but not what. In Settings, each person can leave out the name, or add the message. An invite is never shown in one. The app removes its notifications from Windows' list once the chat is read and when it quits, but we have not checked whether Windows then also deletes them from that file.
- For notifications, the Windows registry keeps the path to an icon in the folder of the profile that was opened last, also after that profile is deleted. It shows where the profile was, and can include the Windows user name.
- Windows can save parts of memory to the disk, for example when the PC runs low on memory or hibernates. Parts of messages or keys could then be left there, outside the encrypted profile. Disk encryption, such as BitLocker, protects them while the PC is off.
- The post-quantum MLS suites follow an IETF draft and may change.
- ML-DSA-44 is used without a classical signature beside it, and its implementation is young.
