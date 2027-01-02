// The box they write in, with what is above it: whom they can mention, emoji, and what they answer.
import { type KeyboardEvent, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Person, savedEmoji, type SavedEmoji } from "./api";
import { drawable, naming, search, toned } from "./emoji";
import { EmojiPanel } from "./EmojiPanel";
import { Picture } from "./Picture";
import { asking, codeOf, labelOf, matching, type Chosen } from "./mentions";
import { called, sending } from "./words";
import type { Draft } from "./write";

/** How many emoji the list offers for what they typed. */
const OFFERED = 8;

/** Something in the list above the box. */
type Choice = { id: string; picture: ReactNode; name: string; take: () => void };

export function Write({ draft, people, type, forget, submit }: {
  draft: Draft;
  people: Person[];
  /** `caret` is where it is now, and `pick` someone they just chose to mention. */
  type: (text: string, caret: number, pick?: Chosen) => void;
  /** They no longer want to answer that message. */
  forget: () => void;
  submit: () => void;
}) {
  const busy = draft.waiting > 0 && !draft.error;
  /** Nearly always it is sent at once, and then this would only flicker. */
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setSlow(false);
    if (!busy) return;
    const timer = setTimeout(() => setSlow(true), 500);
    return () => clearTimeout(timer);
  }, [busy]);

  const box = useRef<HTMLTextAreaElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const [caret, setCaret] = useState(0);
  const [saved, setSaved] = useState<SavedEmoji>({ tone: 0, recent: [] });
  const [unsaved, setUnsaved] = useState("");
  /** Only the last answer counts, or an older one could undo what they picked. */
  const turn = useRef(0);
  function save(used?: string, tone?: number) {
    const mine = ++turn.current;
    savedEmoji(used, tone).then(
      (now) => {
        if (mine !== turn.current) return;
        setSaved(now);
        setUnsaved("");
      },
      (why) => {
        const what = used || tone !== undefined ? "Your emoji choices could not be saved" : "Your emoji choices could not be read";
        if (mine === turn.current) setUnsaved(`${what}: ${why}`);
      },
    );
  }
  useEffect(() => save(), []);

  const person = asking(draft.text, caret);
  const named = person ? null : naming(draft.text, caret);
  const asked = person ?? named;
  /** Where the @ is that or colon is that they do not want a list for. */
  const [closed, setClosed] = useState<number>();
  /** Whether the keyboard is in the box. Without it, the list would only be in the way. */
  const [inside, setInside] = useState(false);
  const wanted = inside && asked?.at !== closed;
  const found: Choice[] = !wanted
    ? []
    : person
      ? matching(people, person.typed).map((one) => ({
          id: `person-${one.id}`,
          picture: <Picture id={one.id} name={one.name} small />,
          name: called(one),
          take: () => choose(one),
        }))
      : named
        ? search(drawable().flat(), named.typed)
            .slice(0, OFFERED)
            .map((one, i) => {
              const emoji = toned(one, saved.tone);
              const take = () => {
                put(emoji, named.at, caret, true);
                save(emoji);
              };
              return { id: `emoji-${i}`, picture: <span className="one">{emoji}</span>, name: one.name, take };
            })
        : [];
  const [at, setAt] = useState(0);
  const chosen = Math.min(at, found.length - 1);
  useEffect(() => setAt(0), [asked?.at, asked?.typed]);
  useEffect(() => {
    if (!asked) setClosed(undefined);
  }, [!asked]);
  useEffect(() => {
    list.current?.children[chosen]?.scrollIntoView({ block: "nearest" });
  }, [chosen]);

  /** Where the caret goes once the text is in the box. */
  const next = useRef<number>(undefined);
  useLayoutEffect(() => {
    if (next.current === undefined) return;
    box.current?.setSelectionRange(next.current, next.current);
    setCaret(next.current);
    next.current = undefined;
  }, [draft.text]);

  /** Puts something in the place of a part of the text, with a space after it if they go on from there. */
  function put(what: string, from: number, to: number, goOn: boolean, pick?: Chosen) {
    const after = draft.text.slice(to);
    const space = goOn && !/^\s/.test(after) ? " " : "";
    const end = from + what.length + (goOn && (space || after.startsWith(" ")) ? 1 : 0);
    const text = draft.text.slice(0, from) + what + space + after;
    if (text === draft.text) {
      // It was the same already, so nothing is drawn again.
      box.current?.setSelectionRange(end, end);
      return setCaret(end);
    }
    next.current = end;
    type(text, from + what.length + space.length, pick);
  }

  function choose(one: Person) {
    if (!asked) return;
    const label = labelOf(one, people);
    put(label, asked.at, caret, true, { at: asked.at, label, code: codeOf(one) });
    box.current?.focus();
  }

  function key(event: KeyboardEvent) {
    // While choosing a character in Japanese and similar, Enter only accepts it.
    if (event.nativeEvent.isComposing) return;
    const move = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (found.length && move) {
      event.preventDefault();
      setAt((chosen + move + found.length) % found.length);
    } else if (found.length && (event.key === "Enter" || event.key === "Tab") && !event.shiftKey) {
      event.preventDefault();
      found[chosen]!.take();
    } else if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      submit();
    } else if (event.key === "Escape" && found.length) {
      setClosed(asked?.at);
    } else if (event.key === "Escape" && draft.answers) {
      forget();
    }
  }

  return (
    <form
      className="writing"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      {found.length > 0 && (
        <ul ref={list} id="people" className="people" role="listbox" aria-label={person ? "Whom to mention" : "Emoji"}>
          {found.map(({ id, picture, name, take }, i) => (
            <li
              key={id}
              id={id}
              role="option"
              aria-selected={i === chosen}
              // Or the box would lose the keyboard first.
              onMouseDown={(event) => event.preventDefault()}
              // Only one is ever marked, and that is the one Enter takes.
              onMouseMove={() => setAt(i)}
              onClick={take}
            >
              {picture}
              <span className="name" dir="auto">
                {name}
              </span>
            </li>
          ))}
        </ul>
      )}
      <p className="error" role="alert">
        {draft.error}
      </p>
      <p className="error" role="alert">
        {unsaved}
      </p>
      <p className="sending" role="status">
        {busy && slow && sending(draft.waiting)}
      </p>
      {draft.answers && (
        <p className="answering">
          <span dir="auto">
            Replying to <b>{draft.answers.name}</b>: {draft.answers.text}
          </span>
          <button
            type="button"
            className="more"
            aria-label="Do not reply to this message"
            title="Cancel"
            onClick={() => {
              forget();
              box.current?.focus();
            }}
          >
            <span aria-hidden="true">×</span>
          </button>
        </p>
      )}
      <div className="write">
        <textarea
          ref={box}
          aria-label="Message"
          aria-autocomplete="list"
          aria-controls={found.length ? "people" : undefined}
          aria-activedescendant={found.length ? found[chosen]!.id : undefined}
          placeholder="Write a message"
          rows={1}
          value={draft.text}
          autoFocus
          spellCheck={false}
          onChange={(event) => {
            setCaret(event.target.selectionStart);
            type(event.target.value, event.target.selectionStart);
          }}
          onFocus={() => setInside(true)}
          onBlur={() => setInside(false)}
          onSelect={(event) => setCaret(event.currentTarget.selectionStart)}
          onKeyDown={key}
        />
        <EmojiPanel
          saved={saved}
          look={() => save()}
          setTone={(tone) => save(undefined, tone)}
          pick={(emoji) => {
            const { selectionStart: from, selectionEnd: to } = box.current!;
            put(emoji, from, to, false);
            save(emoji);
          }}
          leave={() => box.current?.focus()}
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
