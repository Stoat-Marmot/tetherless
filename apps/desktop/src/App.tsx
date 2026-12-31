import { Fragment, type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import {
  type Chat,
  close,
  forgetInvite,
  getHome,
  getMessages,
  type Home,
  type Late,
  type Line,
  type Made,
  makeInvite,
  onChange,
  onClosing,
  onHidden,
  onKeeping,
  onShown,
  readUpTo,
  sawCancelled,
  sawLate,
  send,
  setUnsent,
  setUsing,
} from "./api";
import { arrivals } from "./arrivals";
import { Dunes } from "./Dunes";
import { front } from "./front";
import { InvitePopup, Invites } from "./Invites";
import { type Asked, Member, MemberPopup, Picture } from "./Members";
import { atEnd, below, NEAR, pager, stayed } from "./pages";
import { reader, SEEN_AFTER, saver } from "./reader";
import { refresher, watcher } from "./refresh";
import { ChangePassphrase, Lock, type Way } from "./Lock";
import { KeepRunning, SettingsPage } from "./Settings";
import { Start } from "./Start";
import { cancelledNotice, lateNotice, newBelow, sending, STATES, times } from "./words";
import { type Draft, isUnsent, writer } from "./write";

function Message({ line, found }: { line: Line; found: boolean }) {
  return (
    <li data-number={line.number} className={found ? "found" : undefined}>
      <Picture name={line.name} />
      <div className="body">
        <span className="name">{line.name}</span> <time>{times(line)}</time>
        <p dir="auto">{line.text}</p>
        {line.partly && <span className="state">Update Tetherless to see all of this</span>}
        {line.state && <span className={`state ${line.state}`}>{STATES[line.state]}</span>}
      </div>
    </li>
  );
}

/** Above the first message they have not read. */
const NewLine = () => (
  <li className="new">
    <span>New</span>
  </li>
);

function Write({ draft, type, submit }: { draft: Draft; type: (text: string) => void; submit: () => void }) {
  const busy = draft.waiting > 0 && !draft.error;
  /** Nearly always it is sent at once, and then this would only flicker. */
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setSlow(false);
    if (!busy) return;
    const timer = setTimeout(() => setSlow(true), 500);
    return () => clearTimeout(timer);
  }, [busy]);

  function key(event: KeyboardEvent) {
    // While choosing a character in Japanese and similar, Enter only accepts it.
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      submit();
    }
  }

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <p className="error" role="alert">
        {draft.error}
      </p>
      <p className="sending" role="status">
        {busy && slow && sending(draft.waiting)}
      </p>
      <div className="write">
        <textarea
          aria-label="Message"
          placeholder="Write a message"
          rows={1}
          value={draft.text}
          autoFocus
          spellCheck={false}
          onChange={(event) => type(event.target.value)}
          onKeyDown={key}
        />
        <button className="send" aria-label="Send">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M4 12 20 4 14 20 11 13Z" />
          </svg>
        </button>
      </div>
    </form>
  );
}

/** Starts afresh once a group is deleted, so that nothing about it is left in the next one. */
export function App() {
  const [start, setStart] = useState<{ after: number; home?: Home }>({ after: 0 });
  return <Group key={start.after} first={start.home} over={(home) => setStart(({ after }) => ({ after: after + 1, home }))} />;
}

/** `first` is what is known already. `over` is called when the group they were in is deleted. */
function Group({ first, over }: { first?: Home; over: (home: Home) => void }) {
  const [home, setHome] = useState(first);
  const [chat, setChat] = useState<Chat>({
    lines: [],
    older: false,
    newer: false,
    late: null,
    read: 0,
    news: null,
  });
  const [failed, setFailed] = useState("");
  const [deaf, setDeaf] = useState(false);
  const [draft, setDraft] = useState<Draft>({ text: "", error: "", waiting: 0 });
  /** They tried to close the window while a message was unsent. */
  const [closing, setClosing] = useState(false);
  const [members, setMembers] = useState(true);
  /** The chat is behind the page for opening the profile, or for making or joining a group. */
  /** They use an invite to the group that they are in, as far as their app knows. */
  const [again, setAgain] = useState(false);
  const away = again || !!home?.asks || home?.group === "none" || home?.group === "removed";
  const [settings, setSettings] = useState(false);
  /** The chat is out of sight, so nothing in it can be read. */
  const elsewhere = away || settings;
  /** They clicked the X, and are told that the app keeps running. */
  const [keeping, setKeeping] = useState(false);
  /** What they are doing to the passphrase, and what came of it. */
  const [changing, setChanging] = useState<Way>();
  const working = useRef(false);
  /** The profile is being opened, and the window has not grown yet. */
  const opening = useRef(false);
  const [changed, setChanged] = useState("");
  const [notes, setNotes] = useState<string[]>([]);
  /** Set while they are told that the group moves to new keys. */
  const [rolling, setRolling] = useState(0);
  const rolled = useRef(first?.group === "in" ? first.rolled : undefined);
  const [news] = useState(() => {
    const news = arrivals();
    if (first) news(first);
    return news;
  });
  /** The invite they just made, and whether the list had it yet. */
  const [made, setMade] = useState<Made>();
  const listed = useRef(false);
  /** What they want to do about someone, until they say yes or no. */
  const [chosen, setChosen] = useState<Asked>();
  const list = useRef<HTMLOListElement>(null);
  /** Whether the chat follows new messages. */
  const atBottom = useRef(true);
  /** Where the list was scrolled to when it was last at the bottom. */
  const bottom = useRef(0);
  /** The top message on the screen and how far down it was, so it can stay there. */
  const kept = useRef<{ number: number; top: number }>(undefined);
  /** Whether they were at the end of what was loaded, before the messages now being drawn. */
  const wasAtEnd = useRef(false);
  /** Late messages to go to once they are loaded, and the last one we went to. */
  const goTo = useRef<Late>(undefined);
  const [found, setFound] = useState<number>();
  /** Which late messages they have been told about, and whether that could not be saved. */
  const [told, setTold] = useState(0);
  const [untold, setUntold] = useState("");
  const [reading] = useState(() => reader());
  const [unsaved, setUnsaved] = useState("");
  const [saving] = useState(() =>
    saver(readUpTo, (why) =>
      setUnsaved(why && `This could not be saved, so messages you have read may say "New" again later: ${why}`),
    ),
  );
  /** The message that the line saying "New" is above. */
  const [newLine, setNewLine] = useState<number | null>(null);
  /** The first unseen message, if it was asked for since it was not loaded. */
  const asked = useRef<number>(undefined);
  /** Where we last scrolled to. Anything else is them. */
  const put = useRef(0);
  /** How big the list was then. If that changed, the browser may have moved it, and not them. */
  const size = useRef("");
  const sizeOf = (at: HTMLElement) => `${at.clientHeight} ${at.scrollHeight}`;
  /** How many new messages are below the screen, or null at the end of the chat. */
  const [unseen, setUnseen] = useState<number | null>(null);
  const [pages] = useState(() =>
    pager(
      (around) => getMessages(around, reading.read()),
      () => (isFollowing() ? null : (topLine()?.number ?? null)),
    ),
  );

  /** The first message on the screen, and how far down it is. */
  function topLine() {
    const box = list.current?.getBoundingClientRect();
    const lines = [...(list.current?.querySelectorAll<HTMLElement>("li[data-number]") ?? [])];
    const line = box && lines.find((line) => line.getBoundingClientRect().bottom > box.top);
    return line && { number: Number(line.dataset.number), top: line.getBoundingClientRect().top - box.top };
  }

  const isFollowing = () => atBottom.current && (!list.current || stayed(list.current, bottom.current));

  const [load] = useState(() =>
    refresher({
      getHome,
      getMessages: pages.get,
      showHome: (home) => {
        // The chat does not fit in the small window. `done` reads this again.
        if (opening.current && !home.asks) return;
        const before = rolled.current;
        rolled.current = home.group === "in" ? home.rolled : undefined;
        if (before !== undefined && home.group === "in" && home.rolled > before) setRolling(home.rolled);
        const more = news(home);
        // The member list says it too, so the oldest ones can go.
        if (more.length) setNotes((notes) => [...notes, ...more].slice(-3));
        setHome(home);
      },
      showChat: (chat) => {
        const first = reading.look(chat, isFollowing());
        if (first !== null && !chat.lines.some((l) => l.number === first) && asked.current !== first) {
          // It is too far up, so read that part instead of showing this one.
          asked.current = first;
          pages.show(first);
          void load(true);
          return;
        }
        asked.current = undefined;
        // At once, or whatever they scroll in between would be undone.
        kept.current = topLine();
        wasAtEnd.current = !!list.current && below(list.current) < NEAR;
        pages.shown(chat);
        reading.shown(chat);
        flushSync(() => {
          setChat(chat);
          setNewLine(reading.line());
        });
      },
      showProblem: setFailed,
    }),
  );
  const [writing] = useState(() =>
    writer(send, setDraft, (known) => {
      reading.sent(known);
      toTheEnd();
    }),
  );

  /** Only the last thing they asked for counts, so this forgets any other place we were going to. */
  function toTheEnd() {
    goTo.current = undefined;
    asked.current = undefined;
    pages.forget();
    atBottom.current = true;
    bottom.current = 0;
    put.current = list.current?.scrollTop ?? 0;
    void load(true);
  }

  const lineOf = (number: number) => list.current?.querySelector<HTMLElement>(`li[data-number="${number}"]`);

  /**
   * How far down the list the first unseen message starts, if following new messages would push it
   * off the top of the screen.
   */
  function pushedOff(at: HTMLElement) {
    const number = reading.first();
    const line = number !== null && lineOf(number);
    if (!line) return null;
    const above = line.previousElementSibling;
    const start = above?.classList.contains("new") ? above : line;
    const top = at.scrollTop + start.getBoundingClientRect().top - at.getBoundingClientRect().top;
    return chat.newer || top < at.scrollHeight - at.clientHeight - 1 ? { number: number as number, top } : null;
  }

  /** Works out what is below the screen, and what they have read. */
  function lookBelow() {
    const at = list.current;
    if (!at || (atBottom.current && chat.newer)) return;
    const box = at.getBoundingClientRect();
    const fresh = chat.lines
      .filter((l) => reading.isNew(chat, l))
      .map((l) => ({ number: l.number, is: lineOf(l.number)!.getBoundingClientRect() }));
    const end = atEnd(at, chat.newer);
    setUnseen(end ? null : fresh.filter((l) => l.is.bottom > box.bottom + 1).length + reading.below(chat));
    const whole = fresh.filter(({ is }) => is.top >= box.top - 1 && is.bottom <= box.bottom + 1);
    const before = saving.wanted();
    const again = reading.onScreen(end ? whole.map((l) => l.number) : []);
    if (reading.read() > chat.read) saving.want(reading.read());
    // What is still new depends on it.
    if (saving.wanted() > before) void load(true);
    if (again) timer.current ??= setTimeout(lookAgain, SEEN_AFTER);
  }

  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  function lookAgain() {
    timer.current = undefined;
    latest.current.lookBelow();
  }

  useEffect(() => {
    const changes = watcher(() => onChange(changed), (everything) => void load(everything), setDeaf);
    function changed() {
      void load(true);
    }
    const tick = setInterval(() => {
      changes.tick();
      saving.retry();
    }, 2000);
    return () => {
      clearInterval(tick);
      clearTimeout(timer.current);
      changes.stop();
    };
  }, [load, saving]);

  useEffect(() => {
    let away = false;
    const using = front(
      // Once the window is hidden, only `shown` brings them back, whatever the app says.
      async () => (await setUsing(!elsewhere && !away, document.hasFocus())) && !away,
      (is) => {
        // It would look as if they could type here.
        document.body.classList.toggle("behind", !is);
        const here = is && !elsewhere;
        reading.here(here);
        if (here) void load(true);
      },
    );
    // The page may not notice that its window is gone, and then messages would count as read.
    const hidden = onHidden(() => {
      away = true;
      using.gone();
    }).catch(() => undefined);
    const shown = onShown(() => {
      away = false;
      setSettings(false);
      using.look();
    }).catch(() => undefined);
    return () => {
      using.stop();
      reading.here(false);
      void hidden.then((end) => end?.());
      void shown.then((end) => end?.());
    };
  }, [elsewhere, load, reading]);

  useEffect(() => {
    const stop = onKeeping(() => {
      // Only one thing at a time in front of the chat.
      setMade(undefined);
      setChosen(undefined);
      setKeeping(true);
    }).catch(() => undefined);
    return () => void stop.then((end) => end?.());
  }, []);

  // Someone used it, or it was cancelled or ran out.
  const gone = made && home && !home.invites.some((invite) => invite.id === made.id);
  useEffect(() => {
    if (made && !gone) listed.current = true;
    if (gone && listed.current) forget();
  }, [made, gone]);

  const people = home?.people ?? [];
  /** Nobody, once it is done or no longer possible. */
  const about = chosen && people.find((person) => person.id === chosen.id && person.can.includes(chosen.change));
  useEffect(() => {
    if (chosen && home && !about) setChosen(undefined);
  }, [chosen, home, about]);

  async function invite() {
    const made = await makeInvite();
    if (asking.current) {
      const what = made.copied ? "An invite was copied." : "An invite was made, but it could not be copied.";
      setNotes((notes) => [...notes, `${what} It is in the list of unused invites.`]);
      return void forgetInvite(made.id).catch(() => {});
    }
    listed.current = false;
    setMade(made);
    void load(false);
  }

  function forget() {
    setMade(undefined);
    void load(false);
  }

  // Nothing can be sent to a group they are not in, and the question would be behind that page.
  const unsent = isUnsent(draft) && !away;
  const hadGroup = useRef(false);
  useLayoutEffect(() => {
    if (home?.group === "in" || home?.group === "removed") hadGroup.current = true;
    if (home?.group === "none" && hadGroup.current) over(home);
  }, [home]);
  /** The question about closing is on the screen, and a popup would cover it. */
  const asking = useRef(false);
  const inSettings = useRef(false);
  useLayoutEffect(() => {
    inSettings.current = settings;
    asking.current = closing && unsent;
  });
  useEffect(() => {
    void setUnsent(unsent).catch(() => {});
    if (!unsent) setClosing(false);
  }, [unsent]);
  useEffect(() => {
    const stop = onClosing(() => {
      setClosing(true);
      // Nothing may be in front of the question.
      setSettings(false);
      setKeeping(false);
      setMade(undefined);
      setChosen(undefined);
      if (!working.current) setChanging(undefined);
    }).catch(() => undefined);
    return () => void stop.then((end) => end?.());
  }, []);

  // Whatever had the keyboard in front of the chat is gone, and it would be left nowhere.
  useEffect(() => {
    if (elsewhere || document.activeElement !== document.body) return;
    const next = document.querySelector<HTMLElement>(".notice.problem button") ?? list.current;
    next?.focus({ preventScroll: true });
  }, [elsewhere]);

  // The browser's own menu can reload the page, which would lose the draft. Copy and paste stay.
  useEffect(() => {
    const menu = (event: MouseEvent) => {
      const at = event.target;
      const writing = at instanceof HTMLTextAreaElement || (at instanceof HTMLInputElement && !!at.closest(".field"));
      if (!writing && !getSelection()?.toString()) event.preventDefault();
    };
    document.addEventListener("contextmenu", menu);
    return () => document.removeEventListener("contextmenu", menu);
  }, []);

  /**
   * Puts the list where it should be. It follows new messages, but not past one they have not seen.
   * If they scrolled up to read, what they read stays where it is, whatever was added above it.
   */
  function settle() {
    const at = list.current;
    if (!at) return;
    const late = goTo.current;
    const wanted = late && lineOf(late.first);
    const following = isFollowing();
    const stop = !wanted && following ? pushedOff(at) : null;
    if (wanted) {
      wanted.scrollIntoView({ block: "center" });
      goTo.current = undefined;
      setFound(late.first);
      setTold(late.last);
      sawLate(late.last).then(
        () => {
          setUntold("");
          void load(true);
        },
        (why) => setUntold(`This could not be saved, so the notice may come back later: ${why}`),
      );
    } else if (stop) {
      // With a little of what they have read above it.
      at.scrollTop = stop.top - 70;
      reading.stop(stop.number);
      setNewLine(stop.number);
    } else if (following && chat.newer) {
      // They are going to the end, which is still loading. Scrolling to the end of what is here would
      // look as if they had scrolled there themselves.
      size.current = sizeOf(at);
      return;
    } else if (following) {
      at.scrollTop = at.scrollHeight;
    } else {
      const same = kept.current && lineOf(kept.current.number);
      if (kept.current && same) {
        at.scrollTop += same.getBoundingClientRect().top - at.getBoundingClientRect().top - kept.current.top;
      }
    }
    if (!following || wanted || stop) {
      // Worked out again, since in a short chat nothing scrolls, and the last messages can be added
      // without anyone scrolling.
      atBottom.current = atEnd(at, chat.newer, !wanted && wasAtEnd.current) && !pushedOff(at);
      if (atBottom.current && !wanted) at.scrollTop = at.scrollHeight;
    }
    bottom.current = at.scrollTop;
    kept.current = undefined;
    wasAtEnd.current = false;
    put.current = at.scrollTop;
    size.current = sizeOf(at);
    lookBelow();
  }

  const latest = useRef({ settle, lookBelow });
  useLayoutEffect(() => {
    latest.current = { settle, lookBelow };
  });
  useLayoutEffect(settle, [chat, home, load, newLine]);

  // How much fits on the screen changed. The browser may then move the list, which is not them.
  useEffect(() => {
    const change = () => latest.current.settle();
    const sizes = new ResizeObserver(change);
    sizes.observe(list.current!);
    addEventListener("resize", change);
    return () => {
      sizes.disconnect();
      removeEventListener("resize", change);
    };
  }, []);

  function showLate() {
    if (!chat.late) return;
    reading.moved();
    asked.current = undefined;
    atBottom.current = false;
    goTo.current = chat.late;
    pages.show(chat.late.first);
    void load(true);
  }

  const problem = failed || home?.problem;
  return (
    <>
      <Dunes />
      {home?.asks && <Lock key={home.asks} home={home} failed={failed} opening={opening} done={() => void load(true)} />}
      {away && home && !home.asks && (
        <Start
          // Hearing that they were removed must not stop what they are doing about it.
          key={again ? "again" : home.group}
          home={home}
          failed={failed}
          again={again}
          done={(joined) => {
            if (again && joined) setNotes((notes) => [...notes, "Your friend's app says that you are in the group."]);
            setAgain(false);
            void load(true);
          }}
        />
      )}
      {changing && (
        <ChangePassphrase
          way={changing}
          working={working}
          home={home}
          close={(note) => {
            setChanging(undefined);
            if (!note) return;
            // They may have left the settings meanwhile.
            if (inSettings.current) setChanged(note);
            else setNotes((notes) => [...notes, note]);
            void load(false);
          }}
        />
      )}
      {keeping && <KeepRunning done={() => setKeeping(false)} />}
      {about && chosen && (
        <MemberPopup
          key={`${chosen.id} ${chosen.change}`}
          person={about}
          change={chosen.change}
          done={() => {
            setChosen(undefined);
            void load(false);
          }}
        />
      )}
      {made && <InvitePopup key={made.id} made={made} done={forget} />}
      <main className={`${members ? "" : "no-members"} ${away ? "away" : ""}`}>
        <nav className="panel side">
          <h1>Your group</h1>
          <h2>Text</h2>
          <button className="channel" aria-current={settings ? undefined : "page"} onClick={() => setSettings(false)}>
            <span aria-hidden="true">#</span> general
            {!!home?.unread && (
              <span className="count" aria-label={newBelow(home.unread)}>
                {home.unread}
              </span>
            )}
          </button>
          <div className="me">
            <Picture name="You" />
            <span>
              <span className="name">You</span>
              <span className="role">{home?.on_relay ? "Connected to a relay" : "Not connected to a relay"}</span>
            </span>
          </div>
          <button className="plain open-settings" aria-pressed={settings} onClick={() => setSettings(!settings)}>
            Settings
          </button>
        </nav>

        {settings && <SettingsPage
            home={home}
            note={changed}
            change={(way) => {
              setChanged("");
              setChanging(way);
            }}
            again={() => {
              setSettings(false);
              setAgain(true);
            }}
            done={() => setSettings(false)}
          />}
        <section className={settings ? "panel chat behind" : "panel chat"}>
          <header>
            <h2># general</h2>
            <button className="toggle" aria-pressed={members} onClick={() => setMembers(!members)}>
              Members
            </button>
          </header>
          {home?.notices.map((notice, i) => (
            <p className="notice" key={i}>
              {notice}
            </p>
          ))}
          {notes.length > 0 && (
            <div className="notice" role="status">
              {notes.map((note, i) => (
                <p key={i}>{note}</p>
              ))}
              <button onClick={() => setNotes([])}>OK</button>
            </div>
          )}
          {!!home?.cancelled && (
            <p className="notice cancelled">
              {cancelledNotice(home.cancelled, home.can_invite)}{" "}
              <button onClick={() => void sawCancelled().then(() => load(false), setFailed)}>OK</button>
            </p>
          )}
          <div className="messages">
            <div className="rolling" role="status">
              {rolling > 0 && (
                <p key={rolling} onAnimationEnd={() => setRolling(0)}>
                  Rolling to new keys
                </p>
              )}
            </div>
            <ol
              ref={list}
              tabIndex={0}
              aria-label="Messages"
              onScroll={({ currentTarget: at }) => {
                // It can say so again without having moved, which must not stop us from going to the end.
                // If it has another size now, the browser moves it only when it would go past its end.
                if (size.current !== sizeOf(at) && below(at) < 2) {
                  settle();
                  put.current = at.scrollTop;
                } else if (Math.abs(at.scrollTop - put.current) > 1) {
                  put.current = at.scrollTop;
                  reading.moved();
                  if (asked.current !== undefined) {
                    // They want to be here, not at the line.
                    asked.current = undefined;
                    pages.forget();
                  }
                  atBottom.current = atEnd(at, chat.newer);
                  if (atBottom.current) {
                    bottom.current = at.scrollTop;
                    reading.reachedEnd();
                  }
                }
                lookBelow();
                if ((chat.older && at.scrollTop < 300) || (chat.newer && below(at) < 300)) void load(true);
              }}
            >
              {chat.older && <li className="older">Loading older messages…</li>}
              {chat.lines.map((line) => (
                <Fragment key={line.number}>
                  {line.number === newLine && <NewLine />}
                  <Message line={line} found={line.number === found} />
                </Fragment>
              ))}
              {chat.newer && <li className="older">Loading newer messages…</li>}
            </ol>
            {unseen !== null && (
              <button
                className={unseen ? "jump" : "jump bare"}
                aria-label={unseen ? `${newBelow(unseen)}, go to the newest` : "Go to the newest message"}
                onClick={() => {
                  reading.goToEnd();
                  toTheEnd();
                  // The button is about to go away, and the keyboard would be left nowhere.
                  list.current?.focus({ preventScroll: true });
                }}
              >
                {unseen > 0 && newBelow(unseen)}
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M12 4v15M5 12l7 7 7-7" />
                </svg>
              </button>
            )}
          </div>
          {unsaved && <p className="notice">{unsaved}</p>}
          {untold && <p className="notice">{untold}</p>}
          {deaf && <p className="notice">New messages may take a few seconds to show up here.</p>}
          {chat.late && chat.late.last > told && (
            <p className="notice late">
              {lateNotice(chat.late.count)} <button onClick={showLate}>Show</button>
            </p>
          )}
          {problem && (
            <p className="notice problem">
              {problem}
            </p>
          )}
          {closing && unsent && (
            <p className="notice closing" role="alert">
              A message you wrote has not been sent. If you close now, it may be lost.{" "}
              <button
                autoFocus
                onClick={() => {
                  setClosing(false);
                  // So it asks again next time.
                  void setUnsent(true);
                  // This button is about to go away, and the keyboard would be left nowhere.
                  document.querySelector("textarea")?.focus();
                }}
              >
                Keep open
              </button>
              <button onClick={() => void close()}>Close anyway</button>
            </p>
          )}
          {home?.can_write && <Write draft={draft} type={writing.type} submit={() => void writing.submit(reading.last())} />}
        </section>

        {members && (
          <aside className="panel members">
            <h2>Members, {people.length}</h2>
            <ul>
              {people.map((person) => (
                <Member key={person.id} person={person} ask={(change) => setChosen({ id: person.id, change })} />
              ))}
            </ul>
            {home?.can_invite && (
              <Invites invites={home.invites} make={invite} changed={() => void load(false)} />
            )}
          </aside>
        )}
      </main>
    </>
  );
}
