# 0009: Stolen profiles and moving to another PC

Date: 2026-12-26. Status: approved by the project owner. Moving to another PC was built on 2027-01-02. The rest is planned before friends rely on the app.

## Problem

- An identity can be used on one PC at a time. Moving it by hand could leave two copies that keep replacing each other.
- Someone who copies a whole profile and can unlock it can act as that person. Nobody is told.
- If a whole PC is put back to an earlier state, its record of used message keys goes back too, so keys could be used twice.

## Design

### Moving to another PC
- **Move to another PC** saves an encrypted backup ([0006](0006-backup-and-recovery.md)) and retires that copy.
- Each move has a signed number that only goes up. A copy that sees a higher one stops, and says that the profile has moved. It can go on only if the person asks for that, which is a move of its own. Using a new invite on that PC counts as asking. Its messages can still be read.
- "Use this PC again" undoes a move that nobody finished. It uses up the number too, so that the file cannot be used to finish that move later with what was asked for before. Using the file anew is still a move of its own, which everyone sees.
- An owner who has no admin, or only admins who have asked to leave, cannot move, since nobody could let them back in.
- A restored copy knows which copies it takes the place of. One that it does not know came later, so it stops for that one.
- If one backup is restored on two PCs, the first one that the group accepts wins. Each has a random ID, so that everyone can tell them apart.
- Everyone sees a notice of the move, since a thief could make one too. Friends' apps learn nothing about the hardware or IP address.

### Owner key
A second key for the owner only, locked with a passphrase and used only for choosing admins, removing people as the owner, naming a successor and replacing a stolen profile. A stolen everyday profile is then not enough to do those things. A group gets this key when it is made. Groups made before that do not get one, since nobody relies on the app yet.

### Warning about copies
If a profile seems to be in use in two places, everyone sees it. An ordinary reconnection or a move must not set it off, and it must not reveal IP addresses.

### Replacing a stolen profile
- The person makes a new identity on a clean PC. A backup is no use here, because it holds the key the thief has.
- They call the owner or an admin and read out a short code. A signature from the old key would prove nothing.
- **Replace** removes the old identity and adds the new one in one step, so the group's keys change. Friends compare safety numbers again.
- Admins can replace only ordinary members. Only the owner can replace an admin. Everyone sees who replaced whom.

### A PC put back to an earlier state
Friends' apps are not put back. If one holds something this profile wrote and does not know about, the copy is old, and it is treated like any other old copy. The app checks this with a friend before it encrypts anything after a start.

## Limits

- The thief keeps what they already copied.
- Malware that records the owner's passphrase defeats the owner key. If that is stolen too, start a new group.
- The check with a friend cannot help if no connected friend has the newer messages.

## Still to decide

- How the owner key fits the rule that the owner's version wins ([0004](0004-community-log.md)).
- How an app recognises its own unknown message, since the author is hidden inside the encryption.
- What a group with only its owner does when it cannot check with a friend.
