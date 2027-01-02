// The messages of one channel, and where they are in them.
import { Fragment, type KeyboardEvent, type ReactNode, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { type Chat, copyLink, getMessages, type Home, type Line, openLink, sawLate } from "./api";
import { isFew } from "./emoji";
import { type Asked, LinkMenu, LinkText } from "./LinkText";
import { links, MOST } from "./links";
import { pieces } from "./mentions";
import { Picture } from "./Picture";
import { Unclear } from "./Names";
import { atEnd, below, NEAR, pager, stayed } from "./pages";
import { reader, SEEN_AFTER, type saver } from "./reader";
import { called, lateNotice, newBelow, STATES, times } from "./words";
import type { Answers } from "./write";

/** What the rest of the window can ask of the messages it shows. */
export type View = {
  channel: string;
  get: () => Promise<Chat>;
  show: (chat: Chat) => void;
  /** Whether they are looking at it. */
  here: (is: boolean) => void;
  /** The last new message there is. */
  last: () => number | null;
  /** Their message was sent, and this was the last one when they pressed Enter. */
  sent: (known: number | null) => void;
  focus: () => void;
};

function Message({ line, found, stop, answer, go, open, ask }: {
  line: Line;
  found: boolean;
  /** Whether Tab stops here. The arrow keys go to the other messages. */
  stop: boolean;
  answer?: (to: Answers) => void;
  /** Shows the message that this one answers. */
  go: (number: number) => void;
  /** Opens a link. */
  open: (url: string) => void;
  /** They clicked a link with the right button. */
  ask: (asked: Asked) => void;
}) {
  const { number, answers } = line;
  const name = called({ id: line.author, name: line.name, unclear: line.unclear });
  const text = pieces(line.text, line.mentions);
  const left = { links: MOST };
  const plain = () => text.map((part) => (typeof part === "string" ? part : `@${part.name}`)).join("");
  return (
    <li data-number={number} className={[found && "found", line.for_you && "for-you"].filter(Boolean).join(" ") || undefined}>
      <Picture id={line.author} name={line.name} />
      <div className="body">
        {answers && answers.number !== null && (
          <button className="quote" tabIndex={stop ? 0 : -1} onClick={() => go(answers.number!)}>
            <span className="name" dir="auto">{answers.name}</span> <span dir="auto">{answers.text}</span>
          </button>
        )}
        {answers && answers.number === null && (
          <span className="quote">This answers a message that is not on this PC</span>
        )}
        <span className="name" dir="auto">{line.name}</span> {line.unclear && <Unclear code={line.author} />} <time>{times(line)}</time>
        <p dir="auto" className={isFew(line.text) ? "few" : undefined}>
          {text.map((part, i) =>
            typeof part === "string" ? (
              <LinkText key={i} parts={links(part, left)} tab={stop} open={open} ask={ask} />
            ) : (
              <span key={i} className={part.you ? "mention you" : "mention"}>
                @{part.name}
              </span>
            ),
          )}
        </p>
        {line.partly && <span className="state">Update Tetherless to see all of this</span>}
        {line.state && <span className={`state ${line.state}`}>{STATES[line.state]}</span>}
      </div>
      {answer && (
        <button
          className="reply"
          tabIndex={stop ? 0 : -1}
          aria-label={`Reply to ${name}`}
          onClick={() => answer({ number, name, text: plain().slice(0, 300) })}
        >
          Reply
        </button>
      )}
    </li>
  );
}

/** Above the first message they have not read. */
const NewLine = () => (
  <li className="new">
    <span>New</span>
  </li>
);

/** Starts afresh for each channel, so give it another `key`. It says what it can do in `view`. */
export function Messages({ channel, home, load, saving, here, view, answer, children }: {
  channel: string;
  home?: Home;
  load: (everything: boolean) => Promise<void>;
  saving: ReturnType<typeof saver>;
  /** Whether they are using the window already. */
  here: () => boolean;
  view: { current: View | undefined };
  /** They want to answer a message. Nothing if they cannot write. */
  answer?: (to: Answers) => void;
  children: ReactNode;
}) {
  const [chat, setChat] = useState<Chat>({
    lines: [],
    older: false,
    newer: false,
    late: null,
    read: 0,
    news: null,
  });
  const list = useRef<HTMLOListElement>(null);
  /** Whether the chat follows new messages. */
  const atBottom = useRef(true);
  /** Where the list was scrolled to when it was last at the bottom. */
  const bottom = useRef(0);
  /** The top message on the screen and how far down it was, so it can stay there. */
  const kept = useRef<{ number: number; top: number }>(undefined);
  /** Whether they were at the end of what was loaded, before the messages now being drawn. */
  const wasAtEnd = useRef(false);
  /** A message to go to once it is loaded, and the last one we went to. `late` is for the first of some
   * late ones, and the last of those to come. */
  const goTo = useRef<{ number: number; late?: number }>(undefined);
  /** Whether we stay at that message, although it is close to the end, until they scroll. */
  const stays = useRef(false);
  const [found, setFound] = useState<number>();
  /** The message that has the keyboard, or had it last. */
  const [stop, setStop] = useState<number>();
  /** Which late messages they have been told about, and whether that could not be saved. */
  const [told, setTold] = useState(0);
  const [untold, setUntold] = useState("");
  /** The link they clicked with the right button, and what went wrong with the last one. */
  const [link, setLink] = useState<Asked>();
  const [linkProblem, setLinkProblem] = useState("");
  const closeLink = useCallback(() => setLink(undefined), []);
  const [reading] = useState(() => reader());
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
      (around) => getMessages(channel, around, Math.max(reading.read(), saving.wanted())),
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

  function show(chat: Chat) {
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
  }

  /** Only the last thing they asked for counts, so this forgets any other place we were going to. */
  function toTheEnd() {
    stays.current = false;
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

  // Before the page is drawn, so that no other channel's messages can come here.
  useLayoutEffect(() => {
    const mine: View = {
      channel,
      get: pages.get,
      show,
      here: reading.here,
      last: reading.last,
      sent(known) {
        reading.sent(known);
        toTheEnd();
      },
      focus: () => list.current?.focus({ preventScroll: true }),
    };
    reading.here(here());
    view.current = mine;
    void load(true);
    return () => {
      clearTimeout(timer.current);
      if (view.current === mine) view.current = undefined;
    };
  }, []);

  /**
   * Puts the list where it should be. It follows new messages, but not past one they have not seen.
   * If they scrolled up to read, what they read stays where it is, whatever was added above it.
   */
  function settle() {
    const at = list.current;
    if (!at) return;
    const to = goTo.current;
    const wanted = to && lineOf(to.number);
    const following = isFollowing();
    const stop = !wanted && following ? pushedOff(at) : null;
    if (wanted) {
      wanted.scrollIntoView({ block: "center" });
      goTo.current = undefined;
      // What they pressed may be gone, and the keyboard would be left nowhere.
      wanted.tabIndex = -1;
      wanted.focus({ preventScroll: true });
      setFound(to.number);
      if (to.late !== undefined) {
        setTold(to.late);
        sawLate(channel, to.late).then(
          () => {
            setUntold("");
            void load(true);
          },
          (why) => setUntold(`This could not be saved, so the notice may come back later: ${why}`),
        );
      }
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
      // Going to the end from here would push what they asked for off the top.
      if (wanted) {
        const top = at.scrollTop + wanted.getBoundingClientRect().top - at.getBoundingClientRect().top;
        stays.current = top < at.scrollHeight - at.clientHeight;
      }
      if (stays.current) atBottom.current = false;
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

  function go(number: number, late?: number) {
    reading.moved();
    asked.current = undefined;
    atBottom.current = false;
    goTo.current = { number, late };
    pages.show(number);
    void load(true);
  }

  function withLink(work: (url: string) => Promise<void>, url: string) {
    setLinkProblem("");
    work(url).catch((why) => setLinkProblem(String(why)));
  }
  const open = (url: string) => withLink(openLink, url);

  /** From the buttons of one message to those of the next. */
  function move(event: KeyboardEvent<HTMLElement>) {
    const by = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    const from = by && event.target !== list.current && (event.target as HTMLElement).closest("li");
    if (!from) return;
    event.preventDefault();
    const lines = [...list.current!.querySelectorAll<HTMLElement>("li[data-number]")];
    const next = lines[lines.indexOf(from) + by];
    const inNext = (what: string) => next?.querySelector<HTMLElement>(what);
    (inNext(".reply") ?? inNext("button.quote") ?? inNext("a"))?.focus();
  }

  const last = chat.lines.at(-1)?.number;
  const stopAt = chat.lines.some((line) => line.number === stop) ? stop : last;

  return (
    <>
      <div className="messages">
        {children}
        <ol
          ref={list}
          tabIndex={0}
          aria-label="Messages"
          onKeyDown={move}
          onFocus={({ target }) => {
            const line = target.closest<HTMLElement>("li[data-number]");
            if (line) setStop(Number(line.dataset.number));
          }}
          onScroll={({ currentTarget: at }) => {
            // It can say so again without having moved, which must not stop us from going to the end.
            // If it has another size now, the browser moves it only when it would go past its end.
            if (size.current !== sizeOf(at) && below(at) < 2) {
              settle();
              put.current = at.scrollTop;
            } else if (Math.abs(at.scrollTop - put.current) > 1) {
              put.current = at.scrollTop;
              stays.current = false;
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
              <Message line={line} found={line.number === found} stop={line.number === stopAt} answer={answer} go={go} open={open} ask={setLink} />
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
      {link && <LinkMenu asked={link} open={open} copy={(url) => withLink(copyLink, url)} close={closeLink} />}
      {linkProblem && <p className="notice" role="alert">{linkProblem}</p>}
      {untold && <p className="notice">{untold}</p>}
      {chat.late && chat.late.last > told && (
        <p className="notice late">
          {lateNotice(chat.late.count)} <button onClick={() => chat.late && go(chat.late.first, chat.late.last)}>Show</button>
        </p>
      )}
    </>
  );
}
