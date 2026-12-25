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

1. In each competing version, find the most senior person who wrote any step, using ranks from just before the split.
2. Pick the version with the more senior person.
3. If it is the same person, pick the lower header hash. They can rig this, but only against themselves and people below them.

Removing or demoting someone always takes a person above them. So a removed or demoted admin who signs an old-dated version loses to the version that contains that decision. Once the owner has built on a version, nobody else can replace what came before.

The answer depends only on which headers a device has, never on the order they arrived.

### After a split

- An admin on the winning version re-adds members who followed another version.
- Removals and additions from the losing versions are applied again, but only those whose author still has the authority to make them.
- A member stuck on a losing version signs a request to be added back, naming the latest step they know. It stops counting once they are added again, so it cannot be replayed.
- Members list the encrypted messages they were entitled to read but could not. The original senders send those again, with the same message ID so nobody sees duplicates.
- If a winning step's encrypted half is missing or does not match its header, someone who outranks its author can replace it.
- Admins repair in rank order, a few seconds apart, so they rarely clash.

## Attacks considered

| Attack | Result |
|---|---|
| Retry commits to win | No effect. Rank decides, and the hash matters only between one admin's own versions |
| Removed or demoted admin signs an old-dated version | Loses to the version containing the decision, which a more senior person made |
| Removed or demoted admin hopes honest admins will carry over their old-dated changes | Ignored, because the author no longer has the authority |
| Ordinary member signs a header | Rejected as unauthorised |
| Two admins remove each other | Impossible. Only the higher-ranked one can remove the other |

## Accepted weaknesses

- An owner or admin can undo recent work by themselves and lower-ranked admins, until someone more senior builds on it.
- Changes by an admin who was removed or demoted during a split are not carried over, even honest ones.
- If the owner loses their keys, the remaining admins can keep running the community but nobody can change the admin list.
- A device that has not yet heard about a removal or demotion can briefly follow that admin's version.
- A message sent again goes to everyone in the group at that moment, including anyone who joined after it was first written.
- For up to 7 days, a removed member can write messages that look as if they were sent before their removal. Members refuse them from that person directly, but one passed on by someone else is accepted.
- A current member can fill others' disks, up to 50,000 carried messages of 64 KB. The answer is to remove them.
- Repairs need someone on the winning version who is an admin and online.
- An owner who signs an unusable step blocks the community, because nobody outranks them.
- An admin list set in a losing version must be set again by the owner.

## Bots

Bots are listed in the log but never join the MLS group, so they never hold message keys. They receive only commands addressed to them. Letting bots play audio is designed in M3.
