# 0007: Restricted channels have their own keys

Date: 2026-12-25. Status: approved, not built. The project owner decided that people outside a restricted channel must not be able to read it, rather than the app only hiding it. The details below are proposed, to be built in M2b, after voice.

M2a must allow for this: a channel records which MLS group protects it, even while every channel uses the community's.

## Problem

Everyone in a community shares one MLS group. If a restricted channel used that group's keys, a modified app could read it.

## Design

- Each restricted channel has its own MLS group, with the same cipher suite as the community. Ordinary channels keep using the community group.
- Its text, files, voice and screen sharing use keys from that group only.
- Only the channel's own members can add people. The community owner and admins cannot add themselves. The project owner decided this.
- Someone added to the channel cannot read what was sent before they joined.
- Removing someone from the community also removes them from every restricted channel.
- Members outside the channel may carry its sealed messages, so delivery does not depend on channel members being online together.

## Limits

- Members outside the channel can still learn that it exists, and when and how much is sent. Whether to hide its name and member list is undecided.
- If every member of a channel loses access, nobody can get back in.
- Channel members can always copy or share what they read.
- Each restricted channel adds its own membership changes and split repair.

## Still to decide

- Whether every channel member can add and remove people, or only some of them.
- How someone removed from the community loses the channel keys when no community admin is in the channel. A channel member's app has to make that change.
- How a channel's membership log relates to the community log in decision 0004.
