# 0003: Members carry messages; mailbox nodes are optional

Date: 2026-12-25. Status: accepted by the project owner.

## Context

The app is for one group of friends and will not be distributed more widely. Nobody should have to rent a server or keep a machine on all the time.

## Decision

- Members store and pass on each other's encrypted community messages and files. A sender can leave once one other member has a copy.
- Direct messages may be carried, still sealed, by a mutual friend. This is optional.
- The app shows whether a message is still waiting or is safely held by someone else.
- The app can keep running in the Windows tray, so members overlap more often.
- Mailbox nodes are an optional extra after M5. No feature may depend on one.

## Costs

- If nobody else is online before the sender leaves, the message waits on the sender's device.
- A friend carrying a direct message learns who it is for, roughly when it was sent, and its size.
- Members use some of their own upload and disk space for others.

## Still needed

Relays must be always on. They help devices find a direct path, carry traffic when none exists, and hide IP addresses from unverified members. The project uses iroh's public relays during development. A choice for everyday use is needed before M6.
