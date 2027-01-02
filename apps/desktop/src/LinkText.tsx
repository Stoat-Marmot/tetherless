// Links in a message. The window cannot visit one, so the app gives it to their own browser.
import { type MouseEvent, useEffect, useLayoutEffect, useRef } from "react";
import type { Link } from "./links";

/** A link, where it is in the page, and where they clicked it with the right button. */
export type Asked = { url: string; link: HTMLElement; x: number; y: number };

/** How long a second click may take. Windows waits this long too, unless they changed that. */
const TWICE = 500;

const selected = () => {
  const at = getSelection();
  return at && !at.isCollapsed ? [at.anchorNode, at.anchorOffset, at.focusNode, at.focusOffset] : [];
};

export function LinkText({ parts, ...rest }: {
  /** From `links`. */
  parts: (string | Link)[];
  /** Whether Tab stops at the links. */
  tab: boolean;
  open: (url: string) => void;
  ask: (asked: Asked) => void;
}) {
  return parts.map((part, i) => (typeof part === "string" ? part : <OneLink key={i} part={part} {...rest} />));
}

function OneLink({ part, tab, open, ask }: {
  part: Link;
  tab: boolean;
  open: (url: string) => void;
  ask: (asked: Asked) => void;
}) {
  /** They clicked it once. A second click would bring this window back in front of their browser. */
  const waiting = useRef<{ timer: ReturnType<typeof setTimeout>; open: () => void }>(undefined);
  /** What was selected when they pressed the button. */
  const before = useRef<ReturnType<typeof selected>>([]);
  const now = () => {
    const last = waiting.current;
    waiting.current = undefined;
    clearTimeout(last?.timer);
    last?.open();
  };
  // They want the page, even if the message is gone by then.
  useEffect(() => now, []);
  const middle = (event: MouseEvent) => {
    event.preventDefault();
    if (event.button === 1) open(part.url);
  };
  return (
    <a
      // It has no `href`. With one, the browser part gets ready to visit the site before they click.
      role="link"
      className="web"
      // Or letters around it that are read from right to left could turn it around.
      dir="ltr"
      tabIndex={tab ? 0 : -1}
      onClick={(event) => {
        event.preventDefault();
        // The second click of a double click is not for a second page.
        if (event.detail > 1) return now();
        // They selected a part of it. What a double click selected earlier does not matter.
        const at = selected();
        if (at.length > 0 && at.some((part, i) => part !== before.current[i])) return;
        now();
        waiting.current = { timer: setTimeout(now, TWICE), open: () => open(part.url) };
      }}
      onMouseLeave={now}
      onMouseDown={(event) => {
        before.current = selected();
        // The middle button would also make the chat follow the mouse.
        if (event.button === 1) event.preventDefault();
      }}
      onAuxClick={middle}
      onKeyDown={(event) => {
        if (event.key !== "Enter" || event.repeat) return;
        event.preventDefault();
        open(part.url);
      }}
      onContextMenu={(event) => {
        event.preventDefault();
        ask({ url: part.url, link: event.currentTarget, x: event.clientX, y: event.clientY });
      }}
    >
      {part.shown}
    </a>
  );
}

/** What they can do with the link they clicked with the right button. */
export function LinkMenu({ asked, open, copy, close }: {
  asked: Asked;
  open: (url: string) => void;
  copy: (url: string) => void;
  close: () => void;
}) {
  const menu = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const at = menu.current!;
    at.showPopover();
    at.style.left = `${Math.max(0, Math.min(asked.x, innerWidth - at.offsetWidth - 8))}px`;
    at.style.top = `${Math.max(0, Math.min(asked.y, innerHeight - at.offsetHeight - 8))}px`;
    at.querySelector("button")?.focus();
  }, [asked]);

  // The browser closes it on Escape or a click elsewhere. It also goes once it is no longer at its link,
  // whatever moved that: they scrolled, a message came, or a notice did.
  useEffect(() => {
    const where = () => {
      const { left, top } = asked.link.getBoundingClientRect();
      return `${asked.link.isConnected} ${left} ${top}`;
    };
    const first = where();
    let next = requestAnimationFrame(function look() {
      // This way, the keyboard goes back to the link.
      if (where() !== first) menu.current?.hidePopover();
      else next = requestAnimationFrame(look);
    });
    return () => cancelAnimationFrame(next);
  }, [asked]);

  const pick = (work: (url: string) => void) => () => {
    // First, so that the keyboard goes back to the link.
    menu.current?.hidePopover();
    work(asked.url);
  };
  return (
    <div ref={menu} popover="auto" className="menu at" onToggle={({ newState }) => newState === "closed" && close()}>
      <button onClick={pick(open)}>Open link</button>
      <button onClick={pick(copy)}>Copy link</button>
    </div>
  );
}
