# 0006: Backup and recovery

Date: 2026-12-25. Status: approved by the project owner. Built on 2027-01-02. [How it works](../PROTOCOL.md#backups-and-moving-to-another-pc). [0009](0009-stolen-profiles-and-moving.md) adds safe moves between PCs.

## Problem

An identity exists only on one PC. If that PC is lost, a member has to be invited again as a new person. If it was the owner's, nobody can change the admin list again.

## Design

- The user saves an encrypted backup file and chooses where to keep it. The app never uploads it.
- A passphrase is required, protected with Argon2id and XChaCha20-Poly1305, as profiles already are. A forgotten passphrase cannot be reset.
- The file holds the identity key, contacts, community log and message history.
- It does **not** hold group encryption keys. Restoring old ones could reuse keys that were already used.
- After restoring, the app asks to be added back with fresh keys, as it does after a network split. That replaces the old PC, which stops receiving messages.
- The app suggests a backup when someone makes a group, and the settings show when the last one was saved. An owner without an admin is warned in red to choose one first.

## Limits

- An admin who is up to date must be online to add the restored person back.
- What others sent after the backup was made returns only if members still carry it and the usual rules let the person read it. What the person wrote themselves after it may not return to them.
- Anyone with both the file and its passphrase can act as that person.
- This moves an identity to another PC. It does not allow two PCs at once.

## Still to decide

- How an owner recovers when there is no other admin to add them back. The plan is for a stuck owner or admin to rejoin by themselves with new keys, in a way everyone sees, but only when no working admin can help. An experiment must first show that this works with our cipher suite. Until then, the app should urge the owner to appoint an admin.
