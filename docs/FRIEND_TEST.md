# Testing with a friend

About 20 minutes, with both of you on different home connections and on a call in another app.

This is an experimental text window, not the finished app. Send only throwaway messages. The relay company, n0, can see both your IP addresses and when you connect, but not your messages.

Both of you need the same version of the program. There is no download yet, so one of you builds it, as the [README](../README.md#try-it) explains, and sends the other `tetherless.exe` from the `target\release` folder. A program built this way can contain the Windows user name of whoever built it.

## Start

1. Put `tetherless.exe` in a new folder and double-click it.
2. If Windows says the publisher is unknown, check with each other that the file came from the right person before choosing to run it.
3. If **Smart App Control** blocks it, stop there. Do not turn it off for this test.
4. Wait for `Connected to a relay.` It can take up to 30 seconds.

`WHO` below means the start of the other person's ID, which `/members` shows.

## Steps

| | Who | Do this | What should happen |
|---|---|---|---|
| 1 | Host | `/create`, then `/invite` | A long code starting with `tetherless0:` |
| 2 | Host | Send the code privately | It works once and lasts 24 hours |
| 3 | Friend | `/join` and the code | `You are in the group.` |
| 4 | Both | Type a few messages | They arrive within a second or two |
| 5 | Both | `/verify WHO` | You both see the same 60 digits. Read them out on the call. If they match, both type `/verified WHO` |
| 6 | Friend | `/quit` | The window closes |
| 7 | Host | Send a message, then `/history` | It says `waiting` |
| 8 | Friend | Open the program again | The message arrives, and `waiting` goes away for the host. `/members` still shows the host as `(verified)` |
| 9 | Friend | Turn the internet off for a minute. Both send a message. Turn it back on | Both messages arrive. `/history` shows them in the same order for both of you, and may say `(arrived late)`. Note how long it takes |
| 10 | Host | `/remove WHO`, then send a message | The friend is told, and does not see the message |

## Measure the speed

About 10 minutes, with new throwaway profiles. Do it before step 6, or start again with `/create` and `/invite`.

1. Both type `/stats`. It should list the other person as `relay`.
2. Take turns sending short messages, one at a time, until each of you has sent about 100.
3. Both type `/stats` again before closing the program, because it forgets everything when it closes.

Times count from pressing Enter until the other person's app confirms the message. The relay's delay is included. `/stats` shows no messages, invites or IP addresses, but it does show the names and IDs you see in `/members`.

## Write down

- Any step that did something else, and exactly what the window said
- How long steps 3, 4 and 9 took
- What `/stats` said for each of you
- Any Windows warning

Never post an invite code or a screenshot of one.

## Afterwards

Type `/quit`. To remove everything, delete the program and the `Tetherless` folder in `%LOCALAPPDATA%`. That also deletes the test identity and messages for good. One number stays in the Windows registry, under `HKEY_CURRENT_USER\Software\Tetherless\Profiles`. It does not show whose profile it was.
