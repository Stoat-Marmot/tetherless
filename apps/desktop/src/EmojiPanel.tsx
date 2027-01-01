// The smiley button beside the box, and the emoji that it opens.
import { type KeyboardEvent, useEffect, useId, useRef, useState } from "react";
import type { SavedEmoji } from "./api";
import { drawable, type Emoji, GROUPS, search, toned, TONES } from "./emoji";

/** How many are beside each other. The style has the same number. */
const ROW = 8;
/** Without its skin tone, so that its name can be found. A tone also takes the place of the other one. */
const plain = (emoji: string) => emoji.replace(/\p{Emoji_Modifier}|\uFE0F/gu, "");
const HAND = { emoji: "✋", tones: true };

export function EmojiPanel({ saved, look, pick, setTone, leave }: {
  saved: SavedEmoji;
  /** It was opened, so read again what is saved. */
  look: () => void;
  pick: (emoji: string) => void;
  setTone: (tone: number) => void;
  /** It was closed, and the keyboard would be left at the button. */
  leave: () => void;
}) {
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        ref={button}
        type="button"
        className="smiley"
        popoverTarget={id}
        aria-expanded={open}
        aria-label="Emoji"
        title="Emoji"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M8 14q4 4 8 0M9 9.5v.5M15 9.5v.5" />
        </svg>
      </button>
      <div
        ref={panel}
        id={id}
        popover="auto"
        // So a click beside the buttons leaves the keyboard in here, and `onBlur` hears where it goes.
        tabIndex={-1}
        className="emoji"
        role="dialog"
        aria-label="Emoji"
        onToggle={(event) => {
          const opened = event.newState === "open";
          setOpen(opened);
          if (opened) look();
          else if (document.activeElement === button.current) leave();
        }}
        onBlur={({ relatedTarget: to }) => {
          // Something else took the keyboard, such as a question, and this would be in front of it. The
          // button closes it by itself.
          if (to && to !== button.current && !panel.current?.contains(to)) panel.current?.hidePopover();
        }}
      >
        {open && (
          <Choices
            saved={saved}
            isMine={() => document.activeElement === button.current}
            close={() => panel.current?.hidePopover()}
            setTone={setTone}
            pick={(emoji, more) => {
              if (!more) panel.current?.hidePopover();
              pick(emoji);
              if (!more) leave();
            }}
          />
        )}
      </div>
    </>
  );
}

function Choices({ saved, isMine, close, pick, setTone }: {
  saved: SavedEmoji;
  /** Whether the keyboard is still at the button that opened this. */
  isMine: () => boolean;
  close: () => void;
  /** `more` is whether they want to pick another one after it. */
  pick: (emoji: string, more: boolean) => void;
  setTone: (tone: number) => void;
}) {
  const [all] = useState(drawable);
  const [typed, setTyped] = useState("");
  /** -1 is for the ones they used last. */
  const [group, setGroup] = useState<number>();
  /** Those they used before they opened this, so that none moves while they pick. */
  const [recent, setRecent] = useState(saved.recent);
  const picked = useRef(false);
  useEffect(() => {
    if (!picked.current) setRecent(saved.recent);
  }, [saved.recent]);
  const shown = group ?? (recent.length ? -1 : 0);
  const names = new Map(all.flat().map((one) => [plain(one.emoji), one.name]));
  const used = recent.map((emoji) => ({ emoji, name: names.get(plain(emoji)) ?? "", tones: false }));
  const found: Pick<Emoji, "emoji" | "name" | "tones">[] = typed.trim()
    ? search(all.flat(), typed)
    : shown < 0
      ? used
      : all[shown]!;

  const grid = useRef<HTMLDivElement>(null);
  const box = useRef<HTMLInputElement>(null);
  // If something else took the keyboard just now, this is not what they want to see.
  useEffect(() => (isMine() ? box.current?.focus() : close()), []);
  /** Where Tab stops in the list. The arrow keys go to the others. */
  const [stop, setStop] = useState(0);
  useEffect(() => {
    setStop(0);
    if (grid.current) grid.current.scrollTop = 0;
  }, [typed, shown]);
  const at = Math.min(stop, found.length - 1);

  function choose(one: Pick<Emoji, "emoji" | "tones">, more: boolean) {
    picked.current = true;
    pick(toned(one, saved.tone), more);
  }

  function move(event: KeyboardEvent) {
    const by = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: ROW, ArrowUp: -ROW }[event.key];
    if (!by) return;
    event.preventDefault();
    if (at + by < 0) return void (event.key === "ArrowUp" && box.current?.focus());
    const to = Math.min(at + by, found.length - 1);
    grid.current?.querySelectorAll<HTMLElement>("button")[to]?.focus();
  }

  const title = typed.trim() ? "Found" : shown < 0 ? "Used last" : GROUPS[shown]![0];
  return (
    <>
      <input
        ref={box}
        aria-label="Find an emoji"
        placeholder="Find an emoji"
        value={typed}
        spellCheck={false}
        onChange={(event) => setTyped(event.target.value)}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "Enter") {
            // Or it would send the message that they are still writing.
            event.preventDefault();
            if (typed.trim() && found[0]) choose(found[0], event.shiftKey);
          } else if (event.key === "ArrowDown") {
            event.preventDefault();
            grid.current?.querySelector("button")?.focus();
          }
        }}
      />
      <div className="groups">
        {[...(recent.length ? [["Used last", "🕒", -1] as const] : []), ...GROUPS.map(([name, emoji], i) => [name, emoji, i] as const)].map(
          ([name, emoji, i]) => (
            <button
              key={i}
              type="button"
              aria-label={name}
              title={name}
              aria-pressed={!typed.trim() && i === shown}
              onClick={() => {
                setTyped("");
                setGroup(i);
              }}
            >
              {emoji}
            </button>
          ),
        )}
      </div>
      <h3>{title}</h3>
      <div ref={grid} className="grid" role="group" aria-label={title} onKeyDown={move}>
        {found.map((one, i) => (
          <button
            key={one.emoji}
            type="button"
            tabIndex={i === at ? 0 : -1}
            aria-label={one.name || one.emoji}
            title={one.name}
            onFocus={() => setStop(i)}
            onClick={(event) => choose(one, event.shiftKey)}
          >
            {toned(one, saved.tone)}
          </button>
        ))}
        {!found.length && <p role="status">Nothing was found</p>}
      </div>
      <div className="tones" role="group" aria-label="Skin tone">
        {TONES.map((name, tone) => (
          <button
            key={tone}
            type="button"
            aria-label={name}
            title={name}
            aria-pressed={tone === saved.tone}
            onClick={() => setTone(tone)}
          >
            {toned(HAND, tone)}
          </button>
        ))}
      </div>
    </>
  );
}
