# 0012: Message order comes from what each message follows

Date: 2026-12-28. Status: accepted by the project owner, and built.

## Context

There is no server to decide the order. Messages arrive at different times on each PC, and any PC's clock can be wrong. Going by the clock alone put answers above their questions, and two people who wrote in the same minute each saw their own message first.

## Decision

- Each message names up to 8 of the latest messages its author's app had. It always goes below them.
- Otherwise the time it was written decides. Ties are settled in the same way everywhere, and never by when a message arrived.
- A message also says the latest time its author's app had seen from others. If someone who had the message wrote more than **7 days** before its date, the date is wrong, and that latest time is used instead.

The exact rules are in the [protocol](../PROTOCOL.md#message-order).

## Why 7 days

We compared limits with a small model of random chats, 600 for each case. The numbers are the share of chats where messages from people with a correct clock were over a day out of place.

| Case | No rule | 1 day | 7 days |
|---|---|---|---|
| One clock 10 years ahead | 15% | 0% | 0% |
| One clock 3 days behind | 0% | 14% | 0% |
| One clock 3 days ahead | 3% | 0% | 3% |
| Two clocks 10 years ahead at once | 14% | 9% | 9% |

With 1 day, someone whose clock is a few days slow seems to prove that everyone else's is wrong. The model was simpler than the app, so treat these as a guide.

## Costs

- A message is larger: up to 8 hashes of 32 bytes, and one more time.
- When a missing message arrives, those that follow it can move. The app marks what arrived late.
- Some wrong clocks still spoil the order, and an altered app can choose its own place. Both are in the [threat model](../THREAT_MODEL.md#known-weaknesses).

## Turned down

- **Going by when messages arrive.** It is different on every PC.
- **Internet time.** See [0008](0008-named-successor.md).
