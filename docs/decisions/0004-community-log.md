# 0004: Community log and group split rule

Date: 2026-12-25. Status: accepted, and built in M1. Bots are planned.

## Problem

MLS needs every member to apply membership changes in the same order. Without a server, two admins can commit at once, or a network split can leave two versions of a group. All members must then pick the same version, whatever order they hear about it. The M0 spike compared confirmation tags, which a member could rig by retrying commits until they won.

## Design

Only the owner and admins change membership. Each change is a **header**, signed with ML-DSA-44, that names its parent header, its author, the change, and the hash of the MLS commit that carries it out. Headers form a tree. The first header creates the community, and its hash is the community ID.

Headers can be checked and compared without old MLS keys, so settling a split does not require keeping them.

### Who may do what

Rank order is the owner, then admins in the order the owner listed them, then everyone else.

- Owner and admins may add people and bots, remove bots, and re-add a member whose group state is broken.
- Admins may remove only ordinary members. Only the owner may remove an admin, so that one bad admin cannot remove the others. The owner cannot be removed. Until 2026-12-31, an admin could also remove admins ranked below them.
- Only the owner sets the admin list.

### Choosing between versions

Starting at the first header, wherever a header has several valid children:

1. In each competing version, find the most senior person who wrote any step, using ranks from just before the split.
2. Pick the version with the more senior person.
3. If it is the same person, pick the lower header hash. They can rig this, but only against themselves and people below them.

Removing or demoting an admin always takes the owner. So a removed or demoted admin who signs an old-dated version loses to the version that contains that decision. Once the owner has built on a version, nobody else can replace what came before.

The answer never depends on the order headers arrived in.

### Which headers are kept

A former admin keeps their signing key, so they could sign old-dated headers forever. To stop them filling the log:

- From anyone without authority in the winning version, a device keeps at most 32 headers on losing versions, without their encrypted halves, which nobody needs unless someone senior built on them. It ignores the rest, and tells its peers not to send those again. None of these can change the winner: whoever removed or demoted the author was more senior, and that work already counts for more. They are also skipped when deciding what to redo.
- Headers that arrived while their author still had authority are kept, so devices may hold different sets. They still agree on the winner and on what to redo, except at the limit below.
- The 32 are there for what an honest admin did just before they heard that they were demoted. They say whether a lost channel had been deleted, and who was let in. Until 2027-01-01, whoever heard of the demotion first ignored them, so apps disagreed about where messages belong. Someone who reaches 32 no longer counts for that at all, since each app may have others of theirs.
- If someone who outranks the author built on an ignored header, it is accepted the next time it arrives. Otherwise a device could never follow that person's version.
- When the admin list changes, a device asks its peers again for anything it ignored.
- A header may add, remove or re-add each person only once. The encryption makes all of a header's changes together, so two about one person could leave them with keys after the log says they are gone.
- At most 2,000 headers are kept from any one admin. The owner has no limit, so can always remove them. That includes an admin whose last step nobody can use, or who signed two so that everyone followed the losing one. The owner's app then builds on the last step it could use, if the owner's change removes or demotes someone who made one of the steps in the way. It cannot tell which of them is to blame, since an altered app can build on an honest admin's step.

### After a split

- An admin on the winning version re-adds members who followed another version.
- Removals and additions from the losing versions are applied again, but only those whose author still has the authority to make them. So if someone was made an admin meanwhile, an admin's removal of them is not.
- A member stuck on a losing version signs a request to be added back, naming the latest step they know and the hash of their new joining keys. The step that adds them back carries that request, and every app checks it: the member signed it, it names that step's parent or one before it, they were not added since, and they get those keys. So nobody can be added back without asking, and a request works once in each version of the group. If the version that used it loses to a more senior one, an honest admin's app may use it again. The person's keys no longer work then, so their app asks once more, and they are back a minute or more later.
- Members list the encrypted messages they were entitled to read but could not. The original senders send those again, with the same message ID so nobody sees duplicates.
- Anyone added back after a losing version also sends again what they wrote there, since others may never have stored it.
- If the group still has someone the author had removed, because that removal lost, the message waits until they are gone. After 7 days it is no longer sent by itself, but still goes to members who ask for it once that person is gone.
- Someone who was only ever added on a losing version may see the steps up to the one that beat it, so they know they are not in the group.
- If a winning step's encrypted half is missing or does not match its header, someone who outranks its author can replace it.
- Admins repair in rank order, a few seconds apart, so they rarely clash. If the repairs do not work together, each is tried alone, so one bad request cannot hold up the others.
- One step adds back at most 16 people, because each request is almost 4 KB. The rest follow in the next steps. Those still waiting ask again after each step, for the reason below, so a very large split costs extra traffic.
- Joining keys over 16 KB are refused. So is a second request to be added back that copies someone else's keys. So is any step that leaves the same key in the group twice, even deep inside its key tree.
- If someone else is added while a member waits to be added back, the member makes new keys and asks again, in case theirs were copied. A request that names a later step replaces an earlier one. Someone hostile who always passes on their copy first can still cause delays until they are removed. The log shows them being added back each time.
- Someone who was only ever added on a losing version cannot see later steps, so they cannot tell this has happened. They need a new invite.

### Channels

Added on 2026-12-31. The list of text channels is part of the log too, so that everyone has the same one and nobody without the right can change it.

- The owner and admins make, rename and delete channels. A step can change each channel only once.
- The first channel is there without any step. It has a fixed ID and cannot be deleted.
- Whether a name is allowed goes by fixed lists of characters, and not by what the compiler knows about letters. That changes over the years, and two apps that disagree about a step split the group.
- A step says what a channel is for and whose keys protect it. Today that is always text and the community's keys. Neither can change later, so a channel that everyone can read never turns into one that looks private, or the other way round.
- If two people change the same channel at once, the version with the more senior person wins as usual. The change on the losing version is made again only if the winning version has not touched that channel since, and its author may still make it.
- Deleting only takes a channel off the list. Bringing it back is the same step as making it, with the same ID. The log says nothing about messages.
- Every name a channel ever had stays in the log, and everyone who joins later gets the log.

Steps about channels need version 2 of the header. An app from before that keeps them, and says that an update is needed.

### Leaving

Added on 2027-01-02. Someone who leaves signs a request. An admin's app then takes them out with a step that holds it, which is not the same as removing them. Everyone checks the request, as with one to be added back: it must be from that person, for this group, and from after they were last let in.

- Both take the person out and change the keys. Only someone who could remove them may do either.
- A removal on any version beats letting the person in on another, so nobody gets around it, also not by leaving at the same moment. Taking out someone who asked for it does not: if another admin let them in again at the same time, they had changed their mind. An admin's app then lets them in once more by itself.
- The request names the steps that let them in and the keys they had asked to be added back with. Letting them in counts as a change of mind only if it is none of those. So if they left again after that, they stay out, and an old request to be added back does not count, whoever still has it.
- It also names the latest step they knew, and apps wait for that one first. Otherwise an admin who removes someone and then leaves could lose that removal: once they are out, what they did on a losing version no longer counts.
- Letting someone in on a losing version counts for nothing here if the winning version let them in after the split. They can only have left later than that. Otherwise an admin could make more of these than a request can list, and nobody would take the person out.
- A removal that loses is made again even if the winning version took the person out for leaving. But whoever lets them in later may know of it. The step that does so then names those removals, up to 32, and they are not made again. One that it does not name still counts. So if a removal reaches the inviter only after they came back with a new invite, they are removed once more and need another.
- It is not made again after a split, as a removal is. The request still counts if they have not come back, so an admin's app acts on it again.
- No admin can say that someone asked for it without their signature.
- A request is at most 7 KB, and an app puts at most 8 of these, or requests to be added back, in one step.

Both this step and one that names old removals need version 3 of the header. An app from before that keeps it, and says that an update is needed.

### Moving to another PC

Added on 2027-01-02. The log also says which copy of a profile counts ([0009](0009-stolen-profiles-and-moving.md)).

- A request to be added back can carry a move number and a random ID. The member signs them with the rest of the request. They are signed in a way that differs from an ordinary request, so neither can be passed off as the other.
- Everyone accepts the step only if the number is exactly one higher than the one the log has for that member. If two requests have the same number, the first step wins.
- A step that comes too late for that is ignored, and its author is not blamed. They may not have known of the other one.
- A request can also say that the copy stays as it is, after someone saved their profile to move and then did not. It takes the next number, but gives nobody new keys. So an owner or admin may write it about themselves, unlike a real move. What another copy asked for with that number is then refused.
- An ordinary request to be added back, as after a split, leaves the number as it is.
- If a split is repaired, a move on the losing version is made again like any other request.

These steps need version 4 of the header. An app from before that keeps them, and says that an update is needed.

## Attacks considered

| Attack | Result |
|---|---|
| Retry commits to win | No effect. Rank decides, and the hash matters only between one admin's own versions |
| Removed or demoted admin signs an old-dated version | Loses to the version containing the decision, which a more senior person made |
| Removed or demoted admin hopes honest admins will carry over their old-dated changes | Ignored, because the author no longer has the authority |
| Removed or demoted admin signs endless old-dated headers | 32 are kept and change nothing. The rest are ignored, and not passed on |
| Ordinary member signs a header | Rejected as unauthorised |
| An admin removes the other admins | Impossible. Only the owner can remove an admin |
| An admin adds someone back with keys that they no longer have, to lock them out | Ignored, because the person did not sign a request for it |
| A member signs two requests to leave, so that apps swap them without end | Every app prefers the same one |
| An admin lets someone in many times on old versions, so that they cannot leave | Counts for nothing, because they were let in since |
| An admin uses someone's request a second time | Ignored, because they were added since |

## Accepted weaknesses

- An owner or admin can undo recent work by themselves and lower-ranked admins, until someone more senior builds on it.
- Changes by an admin who was removed or demoted during a split are not carried over, even honest ones.
- If a demoted admin adds someone new before hearing of the demotion, and then puts back an old profile before meeting anyone, nobody has a record of the new person, so nobody can tell them they are not in the group.
- If the owner loses their keys, the remaining admins can keep running the community but nobody can change the admin list. A named successor is planned ([0008](0008-named-successor.md)).
- A device that has not yet heard about a removal or demotion can briefly follow that admin's version.
- A message sent again goes to everyone in the group at that moment, including anyone who joined after it was first written.
- For up to 7 days, a removed member can write messages that look as if they were sent before their removal. Members refuse them from that person directly, but one passed on by someone else is accepted.
- A current member can store up to 10,000 readable and 10,000 unreadable messages a week on each device, of up to 32 KB each, and another 10,000 on a device whose owner joined recently. That is up to about 960 MB. Readable text is kept in the history. The answer is to remove them.
- While unreadable junk fills its limit, a real message that cannot be read is not asked for. Messages that can be read are not affected.
- Someone who sends more than 10,000 messages in a week only stops their own.
- A member can ask for so many old messages that an author's app uses up its weekly half for sending again. Others may then wait up to a week for messages they missed, because members take turns. New messages are not affected. An author who writes over 5,000 messages a week leaves no room for sending again until they write fewer.
- An admin's app adds the same person back at most about once a day if they keep asking. The first few times are faster.
- A current admin can add up to 2,000 steps, each with up to 4 MB of data. Two admins working together can exceed that. The answer is to remove them.
- An admin who reaches 2,000 steps can make no more changes. A hostile one could give some members one set of 2,000 and the others a different set, and so split the group. Removing them heals it.
- While the owner is away, nobody can stop a bad admin. They can remove ordinary members, and stop the group with a step that nobody understands. A named successor would help if the owner is gone for good.
- A profile where an admin had already removed another before 2026-12-31 still opens, but nobody new can join that group. Members who were away at the time do not follow that removal, and stay on the version before it.
- An admin with an altered app can still keep someone out who really asked to be added back, as after a split, which an admin can cause on purpose. They add that person back with a real request, but spoil the encrypted keys for them, which nobody else can see. Or they use the same request again from an earlier step. Another admin's app may add the person back, but the bad admin can repeat it or always answer first. It ends when the owner removes or demotes that admin. The owner can do that even if it is done to them, but not if they are waiting to be added back after an old copy of their profile was put back, since such an app cannot change the group. Letting people rejoin by themselves could close this ([planned](0006-backup-and-recovery.md)).
- An admin can remove an ordinary member and then add them with keys that do not work, so that they are listed but not in the group. Adding someone new carries no request, and an admin may remove them anyway.
- Until 2026-12-31, a step that added someone back did not carry their request. A profile that has such a step still opens, but nobody new can join that group, so the app no longer makes invites for it. Members who were away at the time do not follow that step, and are not told. They stay on the version before it, and what they write can still be read by anyone removed since. Such a group should be made again.
- Repairs need someone on the winning version who is an admin and online.
- An owner who signs an unusable step blocks the community, because nobody outranks them.
- An admin list set in a losing version must be set again by the owner.
- A channel made by an admin who is demoted at that same moment is not carried over. What was written in it is shown in the first channel, unless the channel had been deleted. Until 2027-01-01, it was hidden and then deleted.
- Someone without authority can use those headers to say that such a channel had been deleted, or brought back.
- They can also use them to add a stranger on a losing version. That person is not in the group, but apps then answer their calls, as they do for anyone who was let in and has to be told that it did not count. So a stranger who knows an address can see who is online, and the steps up to there.
- Someone who was added twice, since the first time was on a version that lost, has no "Invited by". If whoever invited them lost their authority later, people who join after that see who added them the second time.
- While the owner is away, a bad admin can delete every channel but the first. Another admin or the owner can bring them back for 7 days. After that, the messages are gone.
- An admin can use up their 2,000 steps by changing channels.

## Bots

Bots are listed in the log but never join the MLS group, so they never hold message keys. They receive only commands addressed to them. They are planned for after M6.
