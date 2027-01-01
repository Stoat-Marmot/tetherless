// The box they write in, with what is above it: whom they can mention, and what they answer.
import { type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Person } from "./api";
import { Picture } from "./Members";
import { asking, codeOf, labelOf, matching, type Chosen } from "./mentions";
import { sending } from "./words";
import type { Draft } from "./write";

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
  const asked = asking(draft.text, caret);
  /** Where the @ is that they do not want a list for. */
  const [closed, setClosed] = useState<number>();
  /** Whether the keyboard is in the box. Without it, the list would only be in the way. */
  const [inside, setInside] = useState(false);
  const found = inside && asked && asked.at !== closed ? matching(people, asked.typed) : [];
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

  function choose(person: Person) {
    if (!asked) return;
    const label = labelOf(person, people);
    const after = draft.text.slice(caret);
    const space = /^\s/.test(after) ? "" : " ";
    next.current = asked.at + label.length + 1;
    const text = draft.text.slice(0, asked.at) + label + space + after;
    type(text, asked.at + label.length + space.length, { at: asked.at, label, code: codeOf(person) });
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
      choose(found[chosen]!);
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
        <ul ref={list} id="people" className="people" role="listbox" aria-label="Whom to mention">
          {found.map((person, i) => (
            <li
              key={person.id}
              id={`person-${person.id}`}
              role="option"
              aria-selected={i === chosen}
              // Or the box would lose the keyboard first.
              onMouseDown={(event) => event.preventDefault()}
              // Only one is ever marked, and that is the one Enter takes.
              onMouseMove={() => setAt(i)}
              onClick={() => choose(person)}
            >
              <Picture name={person.name} small />
              <span className="name" dir="auto">
                {person.name}
              </span>
            </li>
          ))}
        </ul>
      )}
      <p className="error" role="alert">
        {draft.error}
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
          aria-activedescendant={found.length ? `person-${found[chosen]!.id}` : undefined}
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
        <button className="send" aria-label="Send">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M4 12 20 4 14 20 11 13Z" />
          </svg>
        </button>
      </div>
    </form>
  );
}
