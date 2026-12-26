# Threat model

Status: draft. Review at every milestone.

## What we protect
Message, voice, file and screen content; identity and storage keys; members' IP addresses from people they have not verified.

## Adversaries

| Adversary | Can do | Defence | Remaining risk |
|---|---|---|---|
| Network observer | Record all traffic, decrypt later with a quantum computer | Hybrid ML-KEM + X25519 on every connection and in MLS | Sees endpoints, timing and volume |
| Relay operator | See connected IPs, timing, volume; drop traffic | Content encrypted end to end; anyone can run a relay | Learns who talks to whom through it |
| Member carrying a message | Delay or drop it, or see who a direct message is for | Sender's signature and encryption stay in place; several members can carry the same message | Learns some metadata |
| Viewer forwarding a stream | Alter or drop video, because members share the media keys | Sharer's signature on forwarded video, required before forwarding is enabled | Can still drop frames |
| Someone who takes over the GitHub account | Publish a harmful update | Releases need a signature from a key kept off GitHub (planned, M6) | Whoever holds that key can ship anything |
| Mailbox operator (optional) | Store, delay or drop ciphertext | End-to-end encryption; gaps are detectable | Learns metadata; can deny service |
| Unverified member | Read the groups they are in | Relay-only connections hide your IP | Can copy anything sent to them |
| Bot, or whoever hosts it | Misuse what it receives | Never holds group keys; receives only commands; cannot listen by default | Sees who sent each command |
| Removed member | Try to keep reading | Keys change on removal | Keeps everything already received |
| Malicious peer | Send malformed or excessive data | Size limits, fuzzing, Rust, quotas | Undiscovered bugs |
| Stolen device | Read local storage | Encrypted database, optional passphrase | None of this helps on an unlocked device |

## Intended use
One group of friends, not a public service. No independent audit has been arranged, so the app stays labelled experimental.

## Not protected against
- Malware on a member's device.
- An observer who can correlate traffic timing across the network. This is not Tor.
- Verified contacts learning your IP address. That is the trade for lower delay.

## Known weaknesses
- An old copy of a profile is not noticed if the registry was restored along with it, as when a whole PC is rolled back to an earlier image, or if its registry entry was deleted. It could then use message keys twice.
- Windows saves the registry a few seconds late, so a power cut can lose the newest marks. That alone is harmless: the profile is ahead of its mark, and the mark is corrected. But an old copy made in those seconds would not be noticed if it were restored.
- An owner whose profile was replaced with an old copy needs another admin to add them back. If the group was split at the time, that admin may be on the losing side and need adding back too. Then neither can return, and nobody can add or remove anyone. Someone that admin had just added is left out too.
- A PC clock that is far ahead can delete undelivered messages and old keys early. One that stays far behind for over a day can too, once it is corrected.
- Old group keys are kept for 7 days after they are replaced, or longer if the app is closed, up to the last 30 epochs, so members can recover from splits. This weakens forward secrecy.
- Peer IDs are Ed25519. A future quantum attacker could impersonate a peer at the transport layer, but could not forge group messages, which use ML-DSA-44.
- The post-quantum MLS suites follow an IETF draft and may change.
- ML-DSA-44 is used without a classical signature beside it, and its implementation is young.
