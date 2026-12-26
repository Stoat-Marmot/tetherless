# 0008: The owner can name a successor

Date: 2026-12-26. Status: approved by the project owner. Not built. Planned after voice, and before friends rely on the app. The saved formats in M2a must leave room for it.

## Problem

Only the owner can change the admin list. If the owner's profile is lost for good, nobody ever can again.

## Design

1. **Naming.** The owner names a successor, and can change or remove them at any time. Only the owner can remove that person from the group, or an admin could block the plan.
2. **Request.** The successor asks to take over. Everyone sees a notice.
3. **Waiting.** Each member's app waits 14 days from when it first saw the request. Restarting does not reset that, and a jump in the PC's clock while the app is open does not count.
4. **Cancelling.** The owner can cancel with one click. The successor then cannot ask again for 14 days.
5. **Agreeing.** After 14 days without a cancellation, each app signs its agreement by itself.
6. **Taking over.** With agreement from more than half of those who count, the successor becomes the owner and the old owner an ordinary member.

No internet time service is used. It would see IP addresses, and ordinary internet time can be faked.

## Rules against cheating

- Those who count are the members at the owner's last change to the group, without the owner and the successor. A successor who is also an admin therefore cannot add fake friends to win.
- A valid takeover always beats a version of the group without it. Otherwise the old owner's lost or stolen profile could undo it.
- An app that has seen the cancellation never agrees. If most apps missed it, the takeover stands.
- Every agreement names the exact community, request and successor, so it cannot be used twice.

## Limits

- More than half the group, working with the successor, could take over early.
- Someone who steals the owner's profile can cancel a takeover or change the successor. [0009](0009-stolen-profiles-and-moving.md) plans a second key for that.
- It needs at least one member besides the two of them.
- People who left since the owner's last change still count, so a group that has shrunk a lot may never reach a majority.
- It does not bring back the old profile or its messages.
