# 0007: Restricted channels have their own keys

Date: 2026-12-25. The project owner decided that people outside a restricted channel must not be able to read it, rather than the app only hiding it. The details below are proposed, to be built in M2.

## Problem

Everyone in a community shares one MLS group. If a restricted channel used that group's keys, a modified app could read it.

## Design

- Each restricted channel has its own MLS group, with the same cipher suite as the community. Ordinary channels keep using the community group.
- Its text, files, voice and screen sharing use keys from that group only.
- Someone added to the channel cannot read what was sent before they joined.
- Removing someone from the community also removes them from every restricted channel.
- Members outside the channel may carry its sealed messages, so delivery does not depend on channel members being online together.

## Limits

- Members outside the channel can still learn that it exists, and when and how much is sent. Whether to hide its name and member list is undecided.
- Channel members can always copy or share what they read.
- Each restricted channel adds its own membership changes and split repair.

## Still to decide

- Who may add people to a restricted channel, and whether the owner and admins can add themselves. If they can, the channel's members must see it happen.
- How a channel's membership log relates to the community log in decision 0004.
