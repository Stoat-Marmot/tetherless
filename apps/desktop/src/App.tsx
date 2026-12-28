import { type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Chat, getHome, getMessages, type Home, type Line, onChange, type Person, sawLate, send } from "./api";
import { Dunes } from "./Dunes";
import { pager } from "./pages";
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
  const [chat, setChat] = useState<Chat>({ lines: [], older: false, late: [] });
  const [failed, setFailed] = useState("");
  const [draft, setDraft] = useState<Draft>({ text: "", error: "" });
  const [members, setMembers] = useState(true);
  const list = useRef<HTMLOListElement>(null);
  const atBottom = useRef(true);
  /** The top message on the screen and how far down it was, so it can stay there. */
  const kept = useRef<{ number: string; top: number }>(undefined);
  /** A late message to go to once it is loaded, and the last one we went to. */
  const goTo = useRef<number>(undefined);
  const [found, setFound] = useState<number>();
  const [pages] = useState(() => pager(getMessages));

  function keepPlace() {
    const box = list.current?.getBoundingClientRect();
    const lines = [...(list.current?.querySelectorAll<HTMLElement>("li[data-number]") ?? [])];
    const top = box && lines.find((line) => line.getBoundingClientRect().bottom > box.top);
    kept.current = top && { number: top.dataset.number ?? "", top: top.getBoundingClientRect().top - box.top };
  }

  const [load] = useState(() =>
    refresher({
      getHome,
      getMessages: () => pages.get(atBottom.current),
      showHome: setHome,
      showChat: (chat) => {
        keepPlace();
        setChat(chat);
      },
      showProblem: setFailed,
    }),
  );
  const [writing] = useState(() =>
    writer(send, setDraft, () => {
      atBottom.current = true;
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
    const line = (number: number | string) => at.querySelector<HTMLElement>(`li[data-number="${number}"]`);
    const wanted = goTo.current === undefined ? null : line(goTo.current);
    const same = kept.current && line(kept.current.number);
    if (wanted && goTo.current !== undefined) {
      wanted.scrollIntoView({ block: "center" });
      setFound(goTo.current);
      void sawLate(goTo.current).then(() => load(true));
      goTo.current = undefined;
    } else if (atBottom.current) {
      at.scrollTop = at.scrollHeight;
    } else if (kept.current && same) {
      at.scrollTop += same.getBoundingClientRect().top - at.getBoundingClientRect().top - kept.current.top;
    }
    kept.current = undefined;
  }, [chat, home, load]);

  function showLate() {
    const [first] = chat.late;
    if (first === undefined) return;
    atBottom.current = false;
    goTo.current = first;
    pages.show(first);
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
              atBottom.current = at.scrollHeight - at.scrollTop - at.clientHeight < 40;
              if (chat.older && at.scrollTop < 300) {
                pages.older();
                void load(true);
              }
            }}
          >
            {chat.older && <li className="older">Loading older messages…</li>}
            {chat.lines.map((line) => (
              <Message key={line.number} line={line} found={line.number === found} />
            ))}
          </ol>
          {chat.late.length > 0 && (
            <p className="notice late">
              {lateNotice(chat.late.length)} <button onClick={showLate}>Show</button>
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
