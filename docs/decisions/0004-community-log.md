# 0004: Community log and group split rule

Date: 2026-12-25. Status: proposed, for review with M1.

## Problem

MLS needs every member to apply membership changes in the same order. Without a server, two admins can commit at once, or a network split can leave two versions of a group. All members must then pick the same version, whatever order they hear about it. The M0 spike compared confirmation tags, which a member could rig by retrying commits until they won.

## Design

Only the owner and admins change membership. Each change is a **header**, signed with ML-DSA-44, that names its parent header, its author, the change, and the hash of the MLS commit that carries it out. Headers form a tree. The first header creates the community, and its hash is the community ID.

Headers can be checked and compared without old MLS keys, so settling a split does not require keeping them.

### Who may do what

Rank order is the owner, then admins in the order the owner listed them, then everyone else.

- Owner and admins may add people and bots, remove bots, and re-add a member whose group state is broken.
- They may remove only people ranked below them. The owner cannot be removed.
- Only the owner sets the admin list.

### Choosing between versions

Starting at the first header, wherever a header has several valid children:

1. Collect the removals made in every competing version. Work from the highest-ranked author down, and ignore removals by anyone already removed by someone above them.
2. Rule out a version if its first author was removed in a different version.
3. From what remains, pick the version whose first author ranks highest. If every version was ruled out, pick from all of them.
4. If one admin signed two versions, pick the lower header hash. An admin can only rig this against themselves.

The answer depends only on which headers a device has, never on the order they arrived.

### After a split

- An admin on the winning version re-adds members who followed another version.
- Valid removals from the losing versions are applied again, then valid additions.
- A member stuck on a losing version signs a request to be added back, naming the latest step they know. It stops counting once they are added again, so it cannot be replayed.
- Members list the encrypted messages they were entitled to read but could not. The original senders send those again, with the same message ID so nobody sees duplicates.
- If a winning step's encrypted half is missing or does not match its header, someone who outranks its author can replace it.
- Admins repair in rank order, a few seconds apart, so they rarely clash.

## Attacks considered

| Attack | Result |
|---|---|
| Retry commits to win | No effect. Rank decides, and the hash matters only between one admin's own versions |
| Removed admin signs an old-dated version | Ruled out by step 2 once their removal is known |
| Removed admin removes others in that version | Ignored by step 1 |
| Ordinary member signs a header | Rejected as unauthorised |
| Two admins remove each other | Impossible. Only the higher-ranked one can remove the other |

## Accepted weaknesses

- An owner or admin who has not been removed can undo a lower-ranked admin's recent work. They already control membership.
- If the owner loses their keys, the remaining admins can keep running the community but nobody can change the admin list.
- A device that has not yet heard about a removal can briefly follow the removed admin's version.
- A message sent again goes to everyone in the group at that moment, including anyone who joined after it was first written.
- For up to 7 days, a removed member can write messages that look as if they were sent before their removal. Members refuse them from that person directly, but one passed on by someone else is accepted.
- A current member can fill others' disks, up to 50,000 carried messages of 64 KB. The answer is to remove them.
- Repairs need someone on the winning version who is an admin and online.
- An owner who signs an unusable step blocks the community, because nobody outranks them.
- An admin list set in a losing version must be set again by the owner.

## Bots

Bots are listed in the log but never join the MLS group, so they never hold message keys. They receive only commands addressed to them. Letting bots play audio is designed in M3.
