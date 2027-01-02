# 0003: Members carry messages; mailbox nodes are optional

Date: 2026-12-25. Status: accepted by the project owner. Carrying community messages is built, and so is running by the clock. Files, carried direct messages and the mailbox node are planned.

## Context

The app is for one group of friends and will not be distributed more widely. Nobody should have to rent a server or keep a machine on all the time.

## Decision

- Members store and pass on each other's encrypted community messages and files. A sender can leave once another member's app has confirmed a copy.
- Direct messages may be carried, still sealed, by a mutual friend. This is optional.
- The app shows whether a message is still waiting or is safely held by someone else.
- The app keeps running by the clock after its window is closed, unless someone turns that off, so members overlap more often.
- Mailbox nodes are an optional extra after M6. No feature may depend on one.

### Planned mailbox node

The project owner expects to host one, probably on a Raspberry Pi.

- A small program with no window, for 64-bit ARM Linux as well as Windows.
- An admin adds it to the community. It is always shown as a mailbox, and can be removed.
- It never joins the encrypted group. It stores the same sealed items that members already carry, with a disk limit. How long it keeps them is not decided.
- It connects out through a relay like everyone else, so the host opens no ports at home.
- If it is off, members carry messages for each other as before.
- Its host can see who connects, when, and message sizes, but not messages.

## Costs

- If nobody else is online before the sender leaves, the message waits on the sender's device, with no time limit. Friends carry it for 7 days once they have it.
- A friend carrying a direct message learns who it is for, roughly when it was sent, and its size.
- Members use some of their own upload and disk space for others.

## Still needed

Relays are the one always-on service the app needs. Today every connection goes through one. From M3 they also help devices find a direct path, carry traffic when none exists, and hide IP addresses from unverified members. A goal is for verified friends to reconnect without one. See [0010](0010-relays-and-ip-addresses.md).
