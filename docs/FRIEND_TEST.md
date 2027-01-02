# Testing with a friend

About 20 minutes, with both of you on different home connections and on a call in another app. Part 2 takes about 15 more.

This is an early test of the desktop app, not the finished app. Send only throwaway messages. The relay company, n0, can see both your IP addresses and when you connect, but not your messages.

You both need Windows 11, or Windows 10 with its updates installed.

## Make the copy

Both of you need the same version. There is no download yet, so one of you builds it, as the [README](../README.md#try-it) explains. A program built this way can contain the Windows user name of whoever built it.

Put these in a new folder, zip it, and send it to your friend:

- `tetherless-desktop.exe`, from the `target\release` folder
- `Open Tetherless.cmd`, a text file with the two lines below
- `tetherless.exe`, only if you want to do part 2. Build it with `cargo build --release --locked -p tetherless-cli`

```
@echo off
start "" "%~dp0tetherless-desktop.exe" --profile "%~dp0Profile"
```

This keeps the test profile in a `Profile` folder beside the app, away from any other profile.

## Start

1. Extract the zip into a new folder first. Then double-click `Open Tetherless`.
2. If Windows says the publisher is unknown, check with each other that the file came from the right person before choosing to run it.
3. If **Smart App Control** blocks it, stop there. Do not turn it off for this test.

## Part 1: the window

| | Who | Do this | What should happen |
|---|---|---|---|
| 1 | Both | Open the app. When it asks about a passphrase, keep **No, Windows is enough** | You can choose to make or join a group |
| 2 | Host | Make a group, choose a name, click **Invite someone**, and send the invite privately. Keep the app open | After up to 30 seconds, the window says `Connected to a relay`. The invite works once and lasts 24 hours |
| 3 | Friend | Choose **Join a group**, choose a name and paste the invite | You are in within about a minute. The host sees who joined |
| 4 | Both | Send a few messages | They arrive within a second or two |
| 5 | Friend | Click the X and keep Tetherless running. The host sends a message | A notification says who wrote, but not what |
| 6 | Friend | Click the icon by the clock and choose **Quit**. The host sends a message | The host sees `Waiting for a friend's app` |
| 7 | Friend | Open the app again | The message arrives |
| 8 | Friend | Turn the internet off for a minute. Both send a message. Turn it back on | Both messages arrive, in the same order for both of you. Note how long it takes |
| 9 | Either | Optional: turn on a passphrase in Settings, quit, and open the app again | It asks for the passphrase, and your messages are still there |
| 10 | Both | Under **Members**, click the three dots beside your friend and choose **Check safety number**. Read the digits out on a call. If they match, both click **They match** | You both see the same 60 digits. Above the chat, it then says `All codes checked` |
| 11 | Either | Optional: in Settings, click **Choose picture**, pick a photo and save | The other person sees it beside your name within a second or two |
| 12 | Host | Last of all, after part 2 if you do that. Both open the window again and wait until the other shows as connected. Under **Members**, click the three dots beside your friend, choose **Remove from group** and confirm. Then send a message | The friend's chat disappears, and the window says that they were removed |

## Part 2: what still needs the command line

Quit the app first, from the icon by the clock, because only one program can use a profile at a time. Open PowerShell in the same folder and type:

```
.\tetherless.exe --profile Profile
```

If you turned on a passphrase, add `--passphrase`. Wait for `Connected to a relay.`

**Speed.** Both type `/stats`. It should list the other person as `relay`. Take turns sending short messages, one at a time, until each of you has sent about 100. Both type `/stats` again before closing the program, because it forgets everything when it closes.

Times count from pressing Enter until the other person's app confirms the message. The relay's delay is included. `/stats` shows no messages, invites or IP addresses, but it does show the names and IDs you see in `/members`.

Type `/quit` when you are done.

## Write down

- Any step that did something else, and exactly what the app said
- How long steps 3, 4 and 8 took
- What `/stats` said for each of you, if you did part 2
- Any Windows warning

Never post an invite code or a screenshot of one.

## Afterwards

Quit Tetherless from the icon by the clock. The X is not enough. Then delete the folder you made for this test. That deletes the test identity and its messages for good.

**Do not delete a `Tetherless` folder in `%LOCALAPPDATA%`.** It is not part of this test, and may hold a real profile.

If you turned on **Start with Windows**, turn it off in Settings before you quit. Otherwise Windows goes on trying to start the app from the folder you deleted.

Two things stay in the Windows registry, under `HKEY_CURRENT_USER\Software`. Leave them there:

- A number in `Tetherless\Profiles`. It does not show whose profile it was.
- An entry for notifications in `Classes\AppUserModelId\io.github.stoat-marmot.tetherless`. It holds the app's name and where its icon was, so it shows which folder the profile was in. That can include your Windows user name.
