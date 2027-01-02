# Review checklist

Tests written by the person who wrote the code share that person's blind spots. Go through this list for every change, and write down what you found in the pull request.

## What happens if it...

| | Ask |
|---|---|
| **Runs twice** | Two windows, two copies, the same item twice, the same button pressed twice |
| **Is old** | An old profile, an old message, an app that has been offline for weeks |
| **Is from a newer version** | A message, a step, an invite, a profile or a kind of request that this version has never heard of. Is it kept, passed on and explained, and is it read after the update? |
| **Is huge** | Thousands of messages, 2,000 steps, 15 people, the largest item allowed |
| **Arrives late** | Out of order, only partly, or never. What tells the user? |
| **Stops halfway** | Killed, a panic, or a full disk, between any two lines. What is saved, and what was already sent? |
| **Is hostile** | From a stranger, a member, a removed member or a demoted admin. What does one small item cost everyone else? What if it is properly signed, but odd? |
| **Has the wrong time** | A clock hours or years out, or one that moves backwards. Does a library read the clock, or have a time limit of its own, where our tests cannot move it? |
| **Fails quietly** | Is any error ignored? Would the user, or a test, ever know? |

Also check that nothing breaks a rule in `CLAUDE.md`, and that no key, message, invite or IP address reaches a log.

Documents are part of the change. Search `README.md`, `docs/` and `SECURITY.md` for what you changed, and correct every line that is no longer true in the same pull request:

- What a person sees or does: the README and the friend test.
- What is sent, saved or checked, and every number in it: the protocol.
- What someone could still do, or a fault that is left: "Known weaknesses" in the threat model. Leave a fault there only if the project owner has agreed to that.
- Something that was planned and is now built: the table in the README, Part 2 of the protocol, and the status of its decision.
- Each pull request that changes the app gets a line in the history.

## Tests

- Watch each new test fail without the change it is for.
- Try changes to the window in the real app too. A browser with made-up messages cannot show everything.
- Compare speeds with the same job on the same machine, never with a fixed time.
- Anything that reads data from other people needs a target in `fuzz/`. If a format changes, change its example there too.
- If the change adds something a person or an attacker can do, add it to `crates/client/tests/random_group.rs`.
- Changes to encryption, networking or saving also need a reviewer who has not heard the author's reasoning.

## When something slips through

Fix it, add a test, and add a line here.

| Problem | Question that would have found it |
|---|---|
| Removed admin could fill the log | Is hostile |
| Every stored message slowed down new ones | Is huge |
| One profile could be open twice | Runs twice |
| An old profile reused message keys | Is old |
| A panic lost later saves | Stops halfway |
| A full disk while sending lost later saves | Stops halfway |
| A demoted admin's message was never delivered | Arrives late |
| An old copy could send with used keys if adding it back failed | Stops halfway |
| A full disk made a good step look broken, which could split the group | Stops halfway |
| A request for a missed message was lost after a second split | Arrives late |
| A late message reached someone its author had removed | Arrives late |
| Someone added by a demoted admin was never told | Fails quietly |
| An old copy stopped asking to be added back after a panic | Stops halfway |
| An old copy stopped asking to be added back after a restart | Stops halfway |
| If undoing a failed save failed too, the profile might not open again | Stops halfway |
| A full disk that the encryption library hid lost a request | Fails quietly |
| A removed member could make everyone re-read the whole log | Is hostile |
| A new test passed without the fix it was for | Watch each new test fail |
| A speed test failed on slower machines | Compared with a fixed time |
| In a group unchanged for a week, the next change deleted the previous keys at once, so messages still on their way could not be read | Arrives late |
| Nothing tested that old keys are deleted, or that only people who could read a message can have it again | Break the code and see if a test fails |
| Each change to the group slowed down every message for a week | Is huge |
| After about 260,000 messages, two members could no longer sync | Is huge |
| Old keys that could not be deleted went unreported | Fails quietly |
| A message could be lost if its author was away for over a week, because requests for it expired too | Arrives late |
| A message that overtook many older ones made them unreadable for good | Arrives late |
| A message showed as delivered to someone who could not read it | Fails quietly |
| Asking for old messages again could freeze the author's app | Is huge |
| The broken-data tests never tried several kinds of real data | Compare the targets with everything that reads other people's data |
| A broken-data test could fail at random, because its slow setup counted towards the time limit | Compared with a fixed time |
| After missing over 2,000 messages from one person, nothing new from them could be read | Is huge |
| One member could fill everyone's storage and block all new messages for a week | Is hostile |
| Each junk message made every member send a much larger request | Is hostile |
| A message on a step we ignore made two apps resend it every second | Runs twice |
| A clock that had been far ahead kept old keys for too long | Has the wrong time |
| A full disk stopped the app connecting | Fails quietly |
| A peer could ask for everything again and again, and we loaded it all each time | Is hostile |
| A removed person could not be invited back with the same profile | Runs twice |
| A member could make admins add them back without end, filling the log | Is hostile |
| Tidying up invites deleted a valid one if the clock had just been put back a little | Has the wrong time |
| Starting once with the clock far behind deleted undelivered messages and old keys | Has the wrong time |
| Asking for someone's old messages could use up their share, so nobody took their new ones | Is hostile |
| A message showed as delivered while it was still waiting to be read | Fails quietly |
| Nobody told the author of a message that was read late | Arrives late |
| Junk nobody could read yet was loaded again for every new message | Is huge |
| A removed member could keep an app busy by asking for steps they may not have | Is hostile |
| Messages from before someone joined used up their limit for unreadable ones | Is huge |
| Refused messages were not asked for again when there was room | Fails quietly |
| A message from the losing side of a split showed as delivered because someone from that side still had it | Arrives late |
| A full limit made every peer send all refused messages again each hour | Is huge |
| One member's requests could hold up everyone else's for weeks, and froze the app while they were answered | Is hostile |
| Older profiles asked for messages from before they joined | Is old |
| Messages written while the clock was far behind were deleted once it was right | Has the wrong time |
| With the clock behind, years of history counted as this week's | Has the wrong time |
| A new action in the random group test almost never happened, so it proved nothing | Count how often a random test reaches the thing it is for |
| After one refused item, a slow connection could stop catching up until it was replaced | Is huge |
| Old data and keys that could not be deleted were left for an hour, even if the problem lasted a second | Stops halfway |
| A read that failed for a moment made a good step look broken, so the person could not chat until they restarted | Fails quietly |
| A message still said "waiting" after the app had stopped sending it | Arrives late |
| A random test failed because it did not expect an invite to lose to someone who outranks the inviter | Arrives late |
| If an author was removed and invited back, a message someone had asked for arrived up to a week late | Arrives late |
| Asking again when someone was added made authors send old messages that everyone already had, and the new person could read them | Runs twice |
| Repeated requests for old junk held up a request for a message someone really missed | Is hostile |
| A check in the random group test could never fail | Watch each new test fail |
| Someone who was away while a message was sent again never got it, because the author counted a copy that had expired | Arrives late |
| Someone invited back was sent old messages about a week later, because apps kept asking for messages they already had | Is old |
| A message written on the losing side of a split was lost if its author was away for weeks and then added again | Arrives late |
| Thousands of identical address announcements made answering requests about 100 times slower | Is huge |
| The random group test allowed old messages to reach new people, so it could not notice that | Break the code and see if a test fails |
| A member who kept asking for someone's old requests could stop them repeating a request for a message they missed | Is hostile |
| A member could fill storage with made-up posts that their message claimed to replace | Is hostile |
| A test could fail at random, because it checked the exact second that something expired | Compared with a fixed time |
| Someone who came back after a split asked for a message they had already read, and the copy sent in reply reached someone new | Is old |
| A new exchange before sending a message again lost it if its author was only online briefly, or after a month | Arrives late |
| A note about a message was ignored if it arrived before that message | Arrives late |
| Someone away for months forgot what they still needed before asking for it again | Is old |
| An author who was invited back was not asked at once for a message they had told us about | Arrives late |
| A clock that had been a year ahead stopped the weekly requests for a missed message | Has the wrong time |
| Thousands of answers from one author left no room to note a message we still needed, or that we had since read it | Is huge |
| The long version of a speed test had never passed, because it left no room for what it measured | Break the code and see if a test fails |
| About 84 days after an ordinary member joined, nobody could join or be added back, because the encryption library refuses old joining keys | Has the wrong time |
| A PC clock over an hour behind could lock its owner out when someone joined | Has the wrong time |
| A message could go missing if another arrived at the same instant, and an answer could miss the only person connected | Two things at once, with only two people |
| A member could cut the owner off with a joining key too large for anyone else to accept | Is hostile |
| A member could strand everyone who was offline with a joining key that lasted seconds | Is hostile |
| A member could stop all repairs by copying someone's joining key | Is hostile |
| A member could stop anyone new joining with a key copied from inside the group's key tree | Is hostile |
| A member could keep someone locked out by copying their request and passing the copy on first | Is hostile |
| An admin could make someone look removed while they kept the group's keys | Is hostile |
| A member could have an 8 MB request sent to everyone again and again | Is hostile |
| A message from the losing side of a split still showed as delivered if its author was away for over a week | Arrives late |
| After a join that failed, the profile could not create a group | Stops halfway |
| If a save failed, nothing was sent and nobody was told | Fails quietly |
| An old address that arrived late replaced a newer one | Arrives late |
| After putting back an old profile, others could keep an address its owner had left | Is old |
| A power cut just after the first start could lose the key to the profile | Stops halfway |
| Messages that nobody ever confirmed slowed down every connection a little more each year | Is huge |
| Someone who had been removed was told to "try again shortly" when they typed | Fails quietly |
| The random group test called a message sent again needless, though someone had lost it by putting back an old profile | Is old |
| No test noticed if the key that locks a profile stopped being random, or if a forged request to be added back was accepted | Break the code and see if a test fails |
| The random group test judged who was an admin by a change that a full disk had kept from being saved | Stops halfway |
| An older refresh of the window could replace a newer one, so a new message vanished until the next | Two things at once |
| The window could go on saying a message had reached someone after a split was repaired, though it was waiting again | Fails quietly |
| The window said a message was waiting for up to 2 seconds after it had arrived | Arrives late |
| A crash of the desktop window left a report on the disk, which may hold chat text, until the app was next closed normally | Stops halfway |
| With a relative profile folder, the window left its files beside the program and never deleted them | Stops halfway |
| What someone typed while a message was being saved was erased | Two things at once |
| Opening the window on a mistyped folder deleted a folder named `window` in it | Runs with a folder that is not ours |
| Someone left out by a split was told to get a new invite, which was then refused | Fails quietly |
| One failed read hid a new message until something else changed | Fails quietly |
| One request that was never answered froze the window without a sign | Stops halfway |
| The warning that nothing can be sent stayed after it worked again, and could be shown twice | Is old |
| A half-written message was lost when the box went away for a moment, or on F5 | Stops halfway |
| Closing a window could delete files that a newer window was using | Two things at once |
| The window said that nobody got a message, when it only knew that nobody confirmed it | Fails quietly |
| The window was not told when an old message was being sent again | Is old |
| Tabs were removed from messages, which joined words and numbers together | Fails quietly |
| Each confirmation from someone who was removed made us read the database | Is hostile |
| The tests of what the window may do passed with most of its protections switched off | Break the code and see if a test fails |
| The test that a message is announced at once could fail on a slow machine | Compared with a fixed time |
| Messages written after one that was never answered left the box, but were never sent or saved | Stops halfway |
| Tests covered a new function, but not that its answer was used | Watch each new test fail |
| Two people who wrote in the same minute each saw their own message first | Two things at once |
| A message from a newer version would have been dropped without a word, and confirmed as received | Fails quietly |
| Extra bytes at the end of a message were ignored | Fails quietly |
| Every change made the window read the whole history again | Is huge |
| A message with a date in the future was shown as if that were true | Has the wrong time |
| When a missing message arrived, those that follow it could each be moved many times | Is huge |
| A test could not see swapped messages, because everyone wrote the same words | Watch each new test fail |
| One message from a clock that was years ahead put every newcomer's messages above it for good | Has the wrong time |
| Many late messages each had to be clicked away one at a time | Is huge |
| Going to a late message loaded the whole chat after it, again every 2 seconds while a message was waiting | Is huge |
| A question that arrived after its answer was not marked as late | Arrives late |
| Two versions of a message with one ID: each person saw whichever came first | Is hostile |
| One altered app could fill everyone's disk with contents "from a newer version" | Is hostile |
| After going to a late message in a short chat, the window no longer followed new messages | Is old |
| The window lost its place if the first message it had loaded moved | Is old |
| Adding a job to the growth test gave the ones after it a much looser limit | Break the code and see if a test fails |
| The terminal said only once that an update was needed | Fails quietly |
| After a clock that was ahead was put right, late messages were not marked | Has the wrong time |
| What an older version had kept was not read until the next start if the disk was full | Stops halfway |
| After an update, requests from months ago would have been answered | Is old |
| If the notice about late messages could not be dismissed, nothing said why | Fails quietly |
| The random group test never had more messages at the end than one can name, or false times | Break the code and see if a test fails |
| A query meant a person's ID but got a message's, and never ended | Watch each new test fail |
| Scrolling just as new messages were drawn was undone, or jumped to the bottom | Two things at once |
| The rule for wrong dates left out whoever made the group | Has the wrong time |
| What there was no room to keep was asked for at every start, though it could not be read yet | Runs twice |
| If one last message was added just as someone reached the end, the window did not follow new ones | Two things at once |
| Coming back to the window marked everything as read before the chat had moved to what was new | Two things at once |
| Sending, or going to the newest message, from far up could stop halfway, depending on how fast the screen was drawn | Two things at once |
| Tauri said the window was not in use while someone was typing in it, so no new messages were ever pointed out or counted as read. Tests with a made-up window passed | Try changes in the real app |
| Live messages that came just before the missed ones hid them, and marked them as read | Two things at once |
| Someone's wrong clock pulled the chat back up and stopped it from following | Has the wrong time |
| An answer that came after the window had given up made it forget where to go, and could mark everything as read | Stops halfway |
| A message whose wrong date was put right took the line to the top of the chat | Has the wrong time |
| Going to a late message near the end marked others as read, and a quick press on another button was overruled | Two things at once |
| What had been read was not saved again after the disk was full, until one more message came | Stops halfway |
| One warning that something could not be saved was cleared when something else was saved | Fails quietly |
| A notice that went away made the list grow, and the browser moving it looked like someone scrolling to the end | Two things at once |
| No test ran the page itself, and a speed test measured looking for new messages when there were none | Break the code and see if a test fails |
| Cleaning up after the window deleted any folder whose name started like ours | Fails quietly |
| Closing the window lost a message that was waiting behind another, without a word | Stops halfway |
| If the window could not listen for changes, new messages did not show up | Fails quietly |
| A message that was both late and from a wrong clock did not say that it was late | Has the wrong time |
| Messages that came while one was being sent counted as read, because the moment it was sent was used and not the moment Enter was pressed | Two things at once |
| Someone scrolling just as the list changed size was taken for the browser moving it | Two things at once |
| Correcting a long chain of wrong dates read the whole chain again for each message | Is huge |
| Saving what was read was not tried again if the app never answered | Stops halfway |
| Nothing tested that the app itself keeps the window open to ask about an unsent message | Break the code and see if a test fails |
| After "Keep open", what someone typed went nowhere until they clicked in the box | Try changes in the real app |
| If the test browser crashed, the tests waited for it until their time limit | Stops halfway |
| No test noticed if messages that moved up were checked in the wrong order, so some would not be marked as late | Break the code and see if a test fails |
| Someone who was removed could still get in as a new person with an invite they had been given before | Is hostile |
| An app that had been closed could let someone in with an invite from before a removal it had not heard of | Is old |
| The first fix for that took the word of any member, and that could be the person who was removed. The test passed because everyone else was there too | Is hostile |
| If the connection ended just after someone was let in, they could never finish joining | Stops halfway |
| Joining gave the same error for a used invite and for a friend's app that was not open | Fails quietly |
| An invite still worked for someone else after a member had used it to finish joining | Runs twice |
| Someone who had stopped joining was let in up to 10 seconds later | Stops halfway |
| If the inviter's app could not let someone in, they were told it was not open | Fails quietly |
| An admin whose app was catching up after a split was told that only admins can invite | Fails quietly |
| One person could fill an app's memory with requests to join in its first seconds | Is hostile |
| The popup for a new invite could cover the question about an unsent message | Two things at once |
| When a popup closed by itself, what someone typed went nowhere | Two things at once |
| The terminal did not say that invites were cancelled when another admin removed someone | Fails quietly |
| Someone who was left out by a split for a moment was announced as if they had joined again | Runs twice |
| Someone who was joining could look removed for a moment, and that stopped the joining | Arrives late |
| The fix for that told someone let in during a split that they were in no group | Arrives late |
| An invite worked again if its maker lost their role and got it back | Is old |
| A check that a long random run reached enough messages at the end could fail by bad luck | Run it many times |
| If the test browser did not start, the tests never ended and did not say why | Stops halfway |
| Cleaning up after a test browser that crashed could fail at random on Linux | Run it many times |
| A random test failed by bad luck, because a short run never happened to do one of the things it counts | Run it many times |
| A window that opened behind another thought that someone was looking at it, so it showed no notifications until they had used it and left | Try changes in the real app |
| The box for messages blinked in a window behind another, as if it had the keyboard | Try changes in the real app |
| Opening the app again after the X hid it showed an error, and the window stayed hidden | Runs twice |
| A setting went back to the old choice if a message came while it was being saved | Two things at once |
| Settings that could not be read became the usual ones, which show more than some people chose | Fails quietly |
| Quit lost an unsent message without asking, if they had once hidden the window instead of answering | Runs twice |
| A notification that was shown while the app closed stayed behind | Two things at once |
| One failed read lost a notification, if nothing else happened after it | Fails quietly |
| An odd character in a message stopped its notification | Is hostile |
| No test failed when a passphrase change saved the new key before the copy it opens | Break the code and see if a test fails |
| Pressing Escape twice closed the box while a passphrase was being changed, so nobody heard if it failed | Fails quietly |
| After a deletion that was held up, what someone typed became the passphrase of a new profile | Stops halfway |
| The button for the passphrase moved while the settings loaded, so a click could miss it | Two things at once |
| An empty window showed for a moment before it was maximised | Try changes in the real app |
| A move was forgotten if the window was maximised or minimised within a second | Stops halfway |
| Dragging the window to the top of the screen made the app remember where the drag ended | Try changes in the real app |
| A window that filled half a screen went back to an older place, if the app was closed while it was minimised | Arrives late |
| The tests of where the window opens passed with most of the code that uses it taken out | Break the code and see if a test fails |
| A test asked for an invite a moment before the app knew its own address, and failed at random | Run it many times |
| With the window hidden, a system that still said it was in front made new messages count as read. The test for that passed only while it ran fast enough | Run it many times |
| A page that is as large as its window was measured with a scrollbar, so the window first became too large | Try changes in the real app |
| The passphrase page was still there for a moment after the window had grown | Try changes in the real app |
| The window opened in white, and was black for a moment as it grew | Try changes in the real app |
| The small window jumped to its full size. In small steps it trembled, since moving it and changing its size were two calls | Measure where it is each time the screen refreshes |
| Minimised while it grew, the window came back at the size it had reached | Minimise, close and click away while something moves |
| If the chat could not be read right after the right passphrase, the window was empty and did not say why | Make each request fail once |
| The chat could show in the small window for a moment, before it grew | Two things at once |
| A step or message of a kind that only a newer app knows made older apps hang up, without saying why | Is from a newer version |
| Older apps threw away changes to the group that they did not understand, and called what came after them damaged | Is from a newer version |
| Someone joining through an app that needed an update was told to wait a moment and try again | Fails quietly |
| A new kind of message left nothing in the chat of an older app, and came up as late after the update | Is from a newer version |
| A passphrase change that was cut off just before an update would have locked the profile for good | Stops halfway |
| Nonsense from an admin that was kept for an update would have stopped every profile opening after it | Is hostile |
| A newer step on the losing side of a split was not noticed, so an older app went on alone | Arrives late |
| What followed an ignored step from a newer version was asked for again every minute | Runs twice |
| A step from a newer version on top of an ignored one was never kept, and nobody was told | Arrives late |
| One admin could fill 1 GB of everyone's disk with steps that nobody understands, all read into memory at each start | Is huge |
| Any change by the owner undid one from a newer version, even a removal, without a warning | Is from a newer version |
| A step that a later version may let members make would have made older apps hang up | Is from a newer version |
| After one invite to a group from a newer version, joining any other failed until a restart | Runs twice |
| A profile that was cut off at its very first start could not be upgraded | Stops halfway |
| A step just under the size limit was over it after the upgrade | Is huge |
| After a restart, the terminal no longer said that an update was needed | Fails quietly |
| Someone the owner had just made an admin was still removed by another admin's app | Two things at once |
| In the question about removing someone, Remove had the keyboard, so Enter alone would have removed them | Try it with only the keyboard |
| The menu beside a name was in the wrong place for a moment, so a quick click missed it | Run it many times |
| An admin who signed two steps, and showed everyone the losing one first, could stop the group so that not even the owner could remove them | Is hostile |
| The owner's window had no button for an admin whose last change nobody could use | Is hostile |
| Taking away someone's admin role removed them, if another admin had once tried to | Arrives late |
| Whoever passed on an old removal of an admin, which was allowed then, was cut off each time | Is from an older version |
| Pressing Cancel or Escape while someone was being removed hid it if that failed | Fails quietly |
| A new message closed the menu beside a name | Two things at once |
| A change that came just before they said yes was undone without the warning | Two things at once |
| A bad admin could build on an honest one's step, so that the owner was told to remove the honest one and could not remove the bad one | Is hostile |
| An admin could lock anyone out by adding them back with keys that they no longer had, since nobody checked that they had asked | Is hostile |
| Once requests to be added back went into the log, adding back more than 16 people at once would have made a step too large for anyone to accept | Is huge |
| Someone invited to a group that an older version had repaired was listed as a member, but never got in and was not told why | Is from an older version |
| On Linux, a profile that was just closed could still seem to be open for a moment, if the app was starting another program just then | Two things at once |
| Two profiles that were the first to open at the same moment could fail, because SQLite said it was ready before its encryption was. No test shows it each time | Run it many times |
| Right after joining, a check that waits for someone who is coming back also kept a removed person's chat from being deleted on time | Two things at once |
| A test looked at a box in the moment between the browser closing it and the page opening it again, and failed at random | Run it many times |
| A removed person's chat was deleted when the app started, before it could hear that they had been let back in while it was closed | Is old |
| Someone who deleted the chat before their removal was undone was listed as a member, but never got in and could not leave either | Leave and come back |
| Messages that a removed person had deleted were sent to them again once they came back | Leave and come back |
| A removed person's chat could be deleted although a newer version of the app may have let them back in | Is from a newer version |
| Notes, errors and unsent messages about a deleted group showed up in the next one | Leave and come back |
| Someone who was let back in got a pop-up about a message from before they were removed | Leave and come back |
| Deleting a group forgot which address was announced last, so others could take the next one for an old one | Leave and come back |
| Someone who was removed was still told what others in the group had sent, such as that they need an update | Leave and come back |
| Two of the window's tests looked before the page had told the app something, and failed at random on a busy machine | Run it many times |
| A demoted admin may have let someone in whom the others never hear of, and who still knew where they were | Is hostile |
| Two halves of a group that each removed someone while apart both got new addresses, and could never find each other again | Two things at once |
| A new address was shown to someone whose removal had just lost, and kept after they were removed once more | Two things at once |
| After going back to an old copy of a profile whose clock had been ahead, the others ignored every new address | Has the wrong time |
| Someone removed while their PC was off for a day was never told, and could not use a new invite or leave | Arrives late |
| Someone let in by an admin who was demoted at that moment was never told that they were out | Two things at once |
| Two PCs with one profile answered each other's new addresses for ever | Runs twice |
| Someone who was removed at the wrong moment could be called from the new address | Two things at once |
| After a new address, an unused invite still looked fine but led nowhere | Fails quietly |
| Once there were channels, putting a message in its place read every message in the channel first, so a long chat took minutes | Is huge |
| While everyone moved to new addresses, the window said "Not connected to a relay", although the old address still was | Two things at once |
| Someone who came back with a new invite was told twice, in different words | Leave and come back |
| The window's tests pressed Enter in a way that no button or form noticed, so "Enter alone does nothing" was never tested | Watch each new test fail |
| A member could make up thousands of channels, and deleting them later would have locked everyone's app for minutes | Is hostile |
| Deleting a channel read everything the person had ever written in any channel | Is huge |
| An admin's losing steps about channels were hashed again for each channel in them, whenever a step came | Is hostile |
| One text sent as two kinds of message showed up in different channels for different people | Is hostile |
| Two people who were away deleted a channel's messages for good, since neither knew that it was back | Arrives late |
| A message that could not be sent was lost without a word when its channel was deleted | Two things at once |
| Whether a channel's name was allowed depended on the compiler, so two versions of the app could have split the group | Is from a newer version |
| Counting unread messages read every one of them each time anything happened | Is huge |
| With many channels, a new one opened but was out of sight in the list | Is huge |
| "#games" could be made beside "games", and showed as "# #games" | Runs twice |
| "# games was deleted" stayed on the screen after the channel was back | Leave and come back |
| The check with damaged data could fail on a busy machine, because building its example group counted as part of the first try | Run it many times |
| The random group test took someone who was let back in for someone whom the others had heard of, and failed on a known weakness | Two things at once |
| The random group test took someone who needed an update for someone who was not let back in | Is from a newer version |
| One message could name hundreds of made-up people, and each was looked up whenever the chat was shown | Is huge |
| No test noticed if the window was never told about mentions, replies or mutes, because each side was tested with a made-up other side | Break the code and see if a test fails |
| The next message took away the pop-up that said who had mentioned them | Two things at once |
| Tab stopped at every message on the way to the box | Try it with only the keyboard |
| A name typed straight into the next word was sent as text instead of a mention, and it could be a private nickname | Is any of it sent that should not be? |
| A name typed by hand mentioned someone who was called that earlier | Is old |
| A failed message and a reply came back as one text, and all of it became the reply | Stops halfway |
| The terminal stopped saying that it did not show everything in a message | Fails quietly |
| Two files of the page had names that differ only in a capital letter, so it was built on Linux but not on Windows | Try changes in the real app |
| The crossed-out bell had the same style name as the dot for "Not connected", and squashed it | Try changes in the real app |
| In a chat just longer than the window, going to a message left its top cut off, since that close to the end it went on to the end | Try changes in the real app |
| The list of people to mention covered what they were replying to | Try changes in the real app |
| In the smallest window, two letters were left of a muted channel's name | Is huge |
| Nothing tested that the real app waits until a save is safely on the disk, since most tests do not wait | Break the code and see if a test fails |
| The random group test did not expect a deleted message to come back when its author has to send it again after a split | Two things at once |
| After a click beside the buttons in the emoji panel, it stayed in front of the question about an unsent message | Two things at once |
| After an emoji took the place of the same one, the next letters went to the wrong place in the text | Runs twice |
| A skin tone that could not be saved looked as if it was | Fails quietly |
| The browser part got ready to visit a link as soon as the mouse went down on it. In the app that was blocked anyway, and the links no longer hold an address that it can use | Does anything leave this PC before they ask for it? |
| Selecting a part of a link with the mouse opened it | Does anything leave this PC before they ask for it? |
| Scrolling with a link's menu open left the keyboard nowhere | Two things at once |
| The limit on links in a message started again after each mention | Is hostile |
| Someone who pressed Stop just as they began to join was not stopped, since their name was still being saved | Two things at once |
| The button for a nickname had the same style name as a name, and was counted and drawn as one | Try changes in the real app |
| Someone who was removed could get a new name from a member who had not heard of it yet | Is hostile |
| A small L in the place of a capital I made a name that looked the same and was not marked | Is hostile |
| After choosing a name or saying not now, what someone typed went nowhere | Try it with only the keyboard |
| Back did not stop someone from joining while their name was being saved | Two things at once |
| After a refused answer in a pop-up, what someone typed went nowhere | Try it with only the keyboard |
| A rude name could not be hidden once its owner had left | What happens to what they leave behind |
| After a wrong clock and an old copy of the profile, an earlier name replaced the latest | Has the wrong time |
| A clock that jumped far ahead deleted undelivered messages, old keys, deleted channels and a removed person's chat at once | Has the wrong time |
| A clock that jumped far ahead also stopped the app from telling someone that they were removed | Has the wrong time |
| Two apps that connect in different ways each looked offline to the other, and nobody was told why | Is from a newer version |
| Someone who was removed and not reached within 14 days never heard why nobody answered | Arrives late |
| What was written in a channel was hidden and then deleted if the admin who made it was demoted at that moment | Two things at once |
| The first fix for that looked at the demoted admin's steps, but whoever hears of the demotion first never keeps those | Arrives late |
| Turning notifications on or off by the clock said nothing if it could not be saved | Fails quietly |
| A wrong clock that jumped once more was believed at once, since the wait was measured with that same clock | Has the wrong time |
| A wrong clock was believed right at the start, before anyone could connect and disagree | Has the wrong time |
| After a holiday, the app said that someone may have been removed, though it had not been open to hear anyone | Is old |
| Messages of a channel that was deleted on purpose came up in the first one once whoever deleted it was demoted | Two things at once |
| A reply in a lost channel did not count as one, and what was read there was new again after it moved | Two things at once |
| What a newer app wrote in a lost channel could not be read after the update | Is from a newer version |
| Moving a crafted channel shifted every message left in it for each one that moved | Is hostile |
| Moving messages to another channel and back left dates marked as wrong | Runs twice |
| Someone removed while the clock was far behind was never told | Has the wrong time |
| The terminal blamed the group when an inviter's app could not be connected to | Fails quietly |
| The fix for clocks that jump again never believed the clock of someone who opens the app briefly or seldom, so nothing of theirs was ever deleted | Is old |
| A clock that was put right was never believed by someone who opens the app seldom, even if all friends agreed | Has the wrong time |
| After a clock that was far behind, two days alone were enough to say that someone may have been removed | Has the wrong time |
| A friend's app with another version answered, and still counted as nobody | Is from a newer version |
| The first start after an update looked for the answered message in the wrong channel | Is from an older version |
| Messages of a deleted channel showed up for whoever heard of the demotion before the deletion | Two things at once |
| Messages of a channel that was brought back stayed hidden, and were deleted, for whoever never heard that it was back | Two things at once |
| A demoted admin could send the two halves of an old step apart, to get round the limit on its size (found while fixing the two above) | Is hostile |
| The passphrase test failed now and then, since one person wrote before they had the other's message from the same second | Two things at once |
| A demoted admin could make everyone send each other 16 MB of old steps each time they connected | Is hostile |
| A demoted admin could send each person other old steps, so that they disagreed about a lost channel | Is hostile |
| Messages that were hidden late were only deleted after a restart or the next change to the group | Arrives late |
| A demoted admin could make "Invited by" disappear for others | Is hostile |
| A clock that went back to a time that was still wrong was believed a day early, and the friends who disagreed were forgotten | Has the wrong time |
| A clock that jumped after three quiet days said at once that someone may have been removed | Has the wrong time |
| An older copy of a profile folder was not noticed if only a backup had what was written after it, so a key could be used twice | Is old |
| A test failed now and then, because its clock went exactly a day ahead and a second more is too much to believe | Has the wrong time |
| A profile that was never in a group counted as used, so a backup could not take its place. Only a test of the real app side noticed | Try changes in the real app |
| Turning notifications on or off by the clock said nothing while the app was stuck | Fails quietly |
| A speed test failed once while other tests ran, because it measured the small job and the large one at different moments | Run it many times |
| What a copy asked for before "Use this PC again" could be used later, so a hostile admin could have taken the owner's own app out | Is hostile |
| "I have a backup" deleted the profile on this PC before the file was checked | Fails quietly |
| The pages promised that messages written after a backup come back, though one's own may not | Read the words as a new user |
| After a split, an older copy of a profile took over from a newer one without being asked | Two things at once |
| If the disk was full at the moment a copy had to stop, it forgot to say so and to disconnect | Fails quietly |
| A connection made at the moment a copy had to stop stayed open | Two things at once |
| A PC that had stopped could not show its old messages, though the documents said so | Compare the documents with the app |
| Someone who was removed and invited back on their old PC was told that their profile had moved or was stolen | Leave and come back |
| An owner without an admin was told to wait for an admin after using a backup | Read the words as a new user |
| The whole app waited while a backup was written to a slow USB stick | Is huge |
| Junk behind a backup file was copied until the disk was full, and only then refused | Is hostile |
| A message that could not be sent was lost without a question if the app closed after this PC had stopped | Fails quietly |
| A channel that was made and deleted while the group was split could not be brought back by whoever had not followed that version. What was written in it was hidden, and they never knew | Two things at once |
| A message that nobody had confirmed was no longer sent after 7 days, though nobody had it | Arrives late |
| Someone alone in a group encrypted their waiting messages again every few seconds | Runs twice |
| With years of messages that nobody confirmed, looking for those to send again froze the app for half a second every 5 seconds | Is huge |
| The question about someone who was away for months went away for 10 minutes each time the relay was lost for a moment | Two things at once |
| A test that looks for a step with a lower ID gave up after 500 tries, which fails about once in 500 runs | Run it many times |
| A member could name the same made-up message in thousands of others, and freeze the app of someone who had just come back for a minute at a time | Is hostile |
| Someone who installed the app a week before they joined was welcomed back, and so was someone who left within an hour of joining | Is old |
| A message that had been delivered before an update, and then turned out not to be, counted as given up | Is from an older version |
| One address dated in the future stopped the weekly date, so someone who was there every day looked away | Has the wrong time |
| A second time away hid what was said about the first | Runs twice |
| Tests of waiting messages moved the clock by exactly a day, so they failed if a real second passed as well | Has the wrong time |
| A friend whose clock was between two others counted for both, so a right clock was called wrong | Has the wrong time |
| An admin could add someone on two versions of the group, and was then not named as the one who let them in | Is hostile |
| After the PC slept, people on dead connections counted as there, so the group could be changed on old knowledge | Is old |
| The warning about a full disk stayed until somebody sent something | Fails quietly |
| Someone whose only friend never came back could not change their group | Arrives late |
| The keyboard was left nowhere when a button was turned off while it had it | Two things at once |
| Nothing tested that the warning about a full disk reaches the window | Break the code and see if a test fails |
| A new test failed about once in six runs, because the relay made for it sometimes kept its connections after it was shut down | Two things at once |
| Seven tests moved the clock by exactly the day that it may jump, so they failed if a second passed at the wrong moment | Compared with a fixed time |
| If a second began while the app looked at its clock, it counted as a clock that went back. The days counted so far were lost, and so was that friends had disagreed, so a wrong clock could be believed days too late or too early | Has the wrong time |
| One more test moved the clock by exactly the day that it may jump | Compared with a fixed time |
| Six tests allowed between ten seconds and a minute for what they do, which a slow disk can use up | Compared with a fixed time |
| The nightly run that waits for the disk took longer than its time limit, so 100 of 244 tests never ran | Is huge |
| Eleven test profiles on one slow disk waited for it in turn, so a test with ten people joining at once could run out of time | Compared with a fixed time |
| With a slow relay, everyone who stayed after a removal was out of reach for a few seconds, and the window said so | Arrives late |
| A channel that was brought back went to the end of the list | Someone undoes it |
| A message that came during a short look at the window did not count as new | Two things at once |
| Opening the app again right after quitting it showed nothing for three seconds | Runs twice |
| A double click on a link brought the window back in front of the browser | Runs twice |
| After a double click on a link, the next click on it did nothing | Runs twice |
| The menu of a link stayed where it was when a message moved the link | Two things at once |
| Using an invite to a group they were already in said so twice | Runs twice |
| The window showed a plain colour and then an empty group before the chat | Try the window in the real app too |
| Someone who was let in after a split and removed much later was called by the admin who let them in, and whoever had been told was called again after every later removal | Is old |
| A wait meant for a closing app also held up everyone whose profile something else had open | Fails quietly |
| The window was shown before the first messages on a slower machine, because "nothing yet" from a profile that was still opening counted as read | Arrives late |
| The page said that it was drawn before its picture was on the screen, so an older one still came first | Try the window in the real app too |
| What was typed right after the start was lost, since the message box asked for the keyboard while the page was still invisible | Try the window in the real app too |
| An app that started by the clock could take the keyboard, so what was typed went to a chat that nobody saw | Try the window in the real app too |
| Tauri pressed the Alt key for people when Windows did not let the window come to the front | Try the window in the real app too |
| A restored or moved profile forgot who had been told that they are out, and called them again after the next removal (found before it was merged) | Is old |
| Someone who never said that they know they are out got up to 20 more calls after each later removal | Is hostile |
| The reason why the app could not start was hidden for most of a second, behind an empty window (found before it was merged) | Fails quietly |
| A copy of the app opened just as a slow one closed said that the profile was in use (found before it was merged) | Two things at once |
| A PC that someone had moved away from could go on answering at the address of the new one while the relay was slow (found before it was merged) | Arrives late |
| Which copy of the app runs was taken from the time in a folder's name, so one from when the clock was ahead counted as the latest (found before it was merged) | Has the wrong time |
| If Windows refused to uncover the window, nothing noticed (found before it was merged) | Fails quietly |
| A copy of the app that was still opening had not noted yet that it runs, so a second one let an older program come to the front (found before it was merged) | Two things at once |
| A PC that someone had moved away from could stay at an address from before a removal for 2 minutes | Arrives late |
| A test for how soon a message shows compared it with a fixed time, and failed on a busy machine (found before it was merged) | Compared with a fixed time |
| A damaged profile was said to have a wrong passphrase, or to belong to another Windows account | Try the window in the real app too |
| Opening the app twice within half a second, or just after Windows started it, showed an empty window first | Try the window in the real app too |
| A PC that someone had moved away from kept its old address if it could not start another one | Fails quietly |
| A test moved a clock by less than the longest time that it waits for, so it could fail on a very slow machine (found before it was merged) | Run it many times |
| The small window for a new profile had two scrollbars at a scaling of 125%, because the page rounded its height down | Try the window in the real app too |
| Someone who left and used a new invite before they were taken out could not come back, because nobody took anything from them any more | Arrives late |
| Someone whose group had been deleted by its owner could not make or join another | Arrives late |
| Someone who left and came straight back could be taken out by an admin's app that had only heard of the leaving | Arrives late |
| Someone with many old steps could make every app work for minutes, going through all of them for each person who left | Is hostile |
| Someone who was removed could get back in by leaving at the same moment and using an invite | Is hostile |
| An admin who joined later did not know that someone had left, and let them in again with an old request | Arrives late |
| Someone who left while a split had them out was added again, and nobody could take them out | Two things at once |
| Someone who had just asked to be added back, left, and came back was never let in, since the old request was in the way | Leave and come back |
| An admin removed someone and then left. The removal was lost if it arrived after the leaving | Arrives late |
| After a return that failed, the chat that someone had chosen to keep was deleted | Stops halfway |
| Leaving made only the latest request to be added back void, not the ones before | Runs twice |
| Someone who had left was put back by a split, and then counted as a member who had never left | Two things at once |
| Two apps sent each other the same request to leave without end once its author had changed their mind | Runs twice |
| Nobody but the inviter heard that someone had changed their mind | Stops halfway |
| Someone who left while a split had them out stopped calling before anyone knew | Stops halfway |
| Someone who left while a split had them out could still see who was online | Two things at once |
| An invite that was cancelled, or a friend who was not there, still undid the leaving | Stops halfway |
| An admin's app went on calling someone who had left and deleted everything | Stops halfway |
| The terminal told someone who left that they were removed | Fails quietly |
| The page for joining closed and stopped itself as soon as someone who had left was on the list again | Leave and come back |
| Pressing Enter twice left the group, since the keyboard was on the first choice and not on Cancel | Try it with only the keyboard |
| Windows starting the app a second time brought up the window of the one that was running | Runs twice |
| If an app that started by the clock could not start, nothing said so | Fails quietly |
| An app that started by the clock opened its window where a monitor had been when Windows started | Two things at once |
| An admin who left was told that an admin's app would take them out, but only the owner's can | Fails quietly |
| After leaving from the settings, nothing said that it had worked | Fails quietly |
| A background that could not be saved said so only behind the settings, and a slow answer showed the old one for a moment | Fails quietly |
| A folder written with a \ at the end got a second line in Windows' list of what to start | Runs twice |
| Windows went on starting the app for a profile that was deleted, and it asked to make a new one | Is old |
| Someone who had left and deleted the chat was told to delete the rest, with no button for it | Try changes in the real app |
| Someone who came back and left again at once stayed on the list for five minutes, since the inviter's app was still waiting for them | Leave and come back |
| Someone who deleted the chat as they left and then changed their mind was sent it again before they were let in, and their app tried to read it with used keys | Leave and come back |
| Someone could sign two requests to leave that each listed something else, and every app swapped them without end | Is hostile |
| A cancelled invite still undid the leaving if its maker was connected already and took a moment to answer, since the app looked at the older connection | Two things at once |
| The chat that someone had deleted on leaving came back if they changed their mind, left again and chose to keep it | Leave and come back |
| Someone who was removed just as they left was removed again as soon as an admin invited them back | Two things at once |
| If the app closed before the step that let someone back in came, it took them out again and their invite was wasted | Stops halfway |
| An admin could stop someone from leaving by letting them in many times on old versions of the group | Is hostile |
| A request to leave that only a losing step had was not used, so the person was on the list again | Two things at once |
| The check with damaged data called it a fault when a step that it had not damaged changed the group | Run it many times |
| The random group test did not expect a request to leave to arrive before the step that it names | Run it many times |
| The random group test did not expect the app to keep a chat when the removal behind it could not be saved | Run it many times |
| Once leaving and moving were put together, someone who had given up a move could not leave while the group still had to note that | Two things at once |
| Once they were put together, a copy that had left and was then replaced could not be used again | Two things at once |
| The random group test did not expect a copy to forget that it was replaced when that could not be saved | Run it many times |
| The random group test expected someone who uses an invite on a new PC to be in at once, but the group first has to note which PC counts | Run it many times |
| Someone who was let in on a new PC, removed and invited again within a minute was told that the invite had failed, though they were in | Leave and come back |
| A random group test counted what another test did at the same moment, so it failed on GitHub and passed when run by itself | Runs twice |
| A picture that was cut off halfway counted as a whole one (found while building pictures) | Is hostile |
| Someone who changed their picture or name too often and then took it back was never heard, as long as the others stayed connected | Is hostile |
| The keyboard was left nowhere after choosing or removing a picture | Fails quietly |
| A picture that could not be loaded once was not tried again | Fails quietly |
| A very long picture was refused with the wrong reason | Is huge |
| Enter alone showed a picture to everyone, since the first thing in the question was a slider | Runs twice |
| Other data could be hidden in or behind a picture | Is hostile |
| Photos from some phones looked dull, since what they said about their colours was ignored | Is from a newer version |
| Two builds gave the same name to a style, so once they were put together a warning could not be seen (found before it was merged) | Two things at once |
| Someone who deleted the chat and came back saw a message again that they had deleted, because someone else still needed it | Leave and come back |
| Someone who had deleted the chat and come back was told, after some days away, that messages were missing, though they had only deleted them (found before it was merged) | Search for everything that looks at what was changed |
| The random group test called it needless when a message that nobody had confirmed went to someone new, though nobody it was for was left | Run it many times |
| The random group test did not expect an app to hear, just before it sends, that the person a message names is not in the group | Run it many times |
| The random group test did not expect a request to leave to come first when what it names arrives in another order | Run it many times |
