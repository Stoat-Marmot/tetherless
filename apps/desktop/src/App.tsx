import { type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { type Chat, getHome, getMessages, type Home, type Late, type Line, onChange, type Person, sawLate, send } from "./api";
import { Dunes } from "./Dunes";
import { atEnd, below, NEAR, pager, stayed } from "./pages";
import { refresher } from "./refresh";
import { lateNotice, STATES, times } from "./words";
import { type Draft, writer } from "./write";

const LINKS = {
  off: "Not connected",
  relay: "Connected through a relay",
  direct: "Connected directly",
};

function Picture({ name, small }: { name: string; small?: boolean }) {
  return (
    <span className={small ? "picture small" : "picture"} aria-hidden="true">
      {[...name][0]?.toUpperCase()}
    </span>
  );
}

function Message({ line, found }: { line: Line; found: boolean }) {
  return (
    <li data-number={line.number} className={found ? "found" : undefined}>
      <Picture name={line.name} />
      <div className="body">
        <span className="name">{line.name}</span> <time>{times(line)}</time>
        <p dir="auto">{line.text}</p>
        {line.state && <span className={`state ${line.state}`}>{STATES[line.state]}</span>}
      </div>
    </li>
  );
}

function Member({ person }: { person: Person }) {
  return (
    <li>
      <Picture name={person.name} small />
      <span className="who">
        <span className="name">{person.name}</span>
        {person.role && <span className="role">{person.role}</span>}
      </span>
      {!person.you && (
        <span className={`link ${person.link}`} role="img" title={LINKS[person.link]} aria-label={LINKS[person.link]}>
          {person.link !== "off" && person.ping !== null && `${person.ping} ms`}
          <i />
        </span>
      )}
    </li>
  );
}

function Write({ draft, type, submit }: { draft: Draft; type: (text: string) => void; submit: () => void }) {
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

export function App() {
  const [home, setHome] = useState<Home>();
  const [chat, setChat] = useState<Chat>({ lines: [], older: false, newer: false, late: null });
  const [failed, setFailed] = useState("");
  const [draft, setDraft] = useState<Draft>({ text: "", error: "" });
  const [members, setMembers] = useState(true);
  const list = useRef<HTMLOListElement>(null);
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
  const [pages] = useState(() => pager(getMessages, () => (isFollowing() ? null : topLine()?.number ?? null)));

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
      showHome: setHome,
      showChat: (chat) => {
        // At once, or whatever they scroll in between would be undone.
        kept.current = topLine();
        wasAtEnd.current = !!list.current && below(list.current) < NEAR;
        flushSync(() => setChat(chat));
      },
      showProblem: setFailed,
    }),
  );
  const [writing] = useState(() =>
    writer(send, setDraft, () => {
      atBottom.current = true;
      bottom.current = 0;
      void load(true);
    }),
  );

  useEffect(() => {
    const stop = onChange(() => void load(true));
    // It may have changed before we were listening.
    void stop.then(() => load(true));
    // Connections, and messages that are too old to send, are not announced.
    const timer = setInterval(() => void load(false), 2000);
    return () => {
      clearInterval(timer);
      void stop.then((end) => end());
    };
  }, [load]);

  // The browser's own menu can reload the page, which would lose the draft. Copy and paste stay.
  useEffect(() => {
    const menu = (event: MouseEvent) => {
      const writing = event.target instanceof HTMLTextAreaElement;
      if (!writing && !getSelection()?.toString()) event.preventDefault();
    };
    document.addEventListener("contextmenu", menu);
    return () => document.removeEventListener("contextmenu", menu);
  }, []);

  // Follow new messages, unless they scrolled up to read. Then what they read stays where it is,
  // whatever was added above it.
  useLayoutEffect(() => {
    const at = list.current;
    if (!at) return;
    const line = (number: number) => at.querySelector<HTMLElement>(`li[data-number="${number}"]`);
    const late = goTo.current;
    const wanted = late && line(late.first);
    const same = kept.current && line(kept.current.number);
    if (wanted) {
      wanted.scrollIntoView({ block: "center" });
      // In a short chat nothing scrolls, so nothing else would notice that this is the end.
      atBottom.current = atEnd(at, chat.newer);
      bottom.current = at.scrollTop;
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
    } else if (isFollowing()) {
      at.scrollTop = at.scrollHeight;
      bottom.current = at.scrollTop;
    } else {
      if (kept.current && same) {
        at.scrollTop += same.getBoundingClientRect().top - at.getBoundingClientRect().top - kept.current.top;
      }
      // Worked out again, since keeping the place can move the list further down than the bottom was,
      // and the last messages can be added without anyone scrolling.
      atBottom.current = atEnd(at, chat.newer, wasAtEnd.current);
      if (atBottom.current) at.scrollTop = at.scrollHeight;
      bottom.current = at.scrollTop;
    }
    kept.current = undefined;
    wasAtEnd.current = false;
  }, [chat, home, load]);

  function showLate() {
    if (!chat.late) return;
    atBottom.current = false;
    goTo.current = chat.late;
    pages.show(chat.late.first);
    void load(true);
  }

  const people = home?.people ?? [];
  const problem = failed || home?.problem;
  return (
    <>
      <Dunes />
      <main className={members ? "" : "no-members"}>
        <nav className="panel side">
          <h1>Your group</h1>
          <h2>Text</h2>
          <button className="channel" aria-current="page">
            <span aria-hidden="true">#</span> general
          </button>
          <div className="me">
            <Picture name="You" />
            <span>
              <span className="name">You</span>
              <span className="role">{home?.on_relay ? "Connected to a relay" : "Not connected to a relay"}</span>
            </span>
          </div>
        </nav>

        <section className="panel chat">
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
          <ol
            ref={list}
            tabIndex={0}
            aria-label="Messages"
            onScroll={({ currentTarget: at }) => {
              atBottom.current = atEnd(at, chat.newer);
              if (atBottom.current) bottom.current = at.scrollTop;
              if ((chat.older && at.scrollTop < 300) || (chat.newer && below(at) < 300)) void load(true);
            }}
          >
            {chat.older && <li className="older">Loading older messages…</li>}
            {chat.lines.map((line) => (
              <Message key={line.number} line={line} found={line.number === found} />
            ))}
            {chat.newer && <li className="older">Loading newer messages…</li>}
          </ol>
          {untold && <p className="notice">{untold}</p>}
          {chat.late && chat.late.last > told && (
            <p className="notice late">
              {lateNotice(chat.late.count)} <button onClick={showLate}>Show</button>
            </p>
          )}
          {problem && <p className="notice">{problem}</p>}
          {home?.can_write && <Write draft={draft} type={writing.type} submit={() => void writing.submit()} />}
        </section>

        {members && (
          <aside className="panel members">
            <h2>Members, {people.length}</h2>
            <ul>
              {people.map((person) => (
                <Member key={person.id} person={person} />
              ))}
            </ul>
          </aside>
        )}
      </main>
    </>
  );
}
