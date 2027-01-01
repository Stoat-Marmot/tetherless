// Links in a message. The window cannot visit one, so the app gives it to their own browser.
import { type MouseEvent, useEffect, useLayoutEffect, useRef } from "react";
import type { Link } from "./links";

/** A link, and where they clicked it with the right button. */
export type Asked = { url: string; x: number; y: number };

export function LinkText({ parts, tab, open, ask }: {
  /** From `links`. */
  parts: (string | Link)[];
  /** Whether Tab stops at the links. */
  tab: boolean;
  open: (url: string) => void;
  ask: (asked: Asked) => void;
}) {
  return parts.map((part, i) => {
    if (typeof part === "string") return part;
    const click = (event: MouseEvent) => {
      event.preventDefault();
      // They selected a part of it.
      if (event.button === 0 && !getSelection()?.isCollapsed) return;
      // The second click of a double click is not for a second page.
      if (event.button < 2 && event.detail < 2) open(part.url);
    };
    return (
      <a
        key={i}
        // It has no `href`. With one, the browser part gets ready to visit the site before they click.
        role="link"
        className="web"
        // Or letters around it that are read from right to left could turn it around.
        dir="ltr"
        tabIndex={tab ? 0 : -1}
        onClick={click}
        // The middle button, which would also make the chat follow the mouse.
        onMouseDown={(event) => event.button === 1 && event.preventDefault()}
        onAuxClick={click}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || event.repeat) return;
          event.preventDefault();
          open(part.url);
        }}
        onContextMenu={(event) => {
          event.preventDefault();
          ask({ url: part.url, x: event.clientX, y: event.clientY });
        }}
      >
        {part.shown}
      </a>
    );
  });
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

  // The browser closes it on Escape or a click elsewhere. If they scroll, it is no longer at its link.
  useEffect(() => {
    // This way, the keyboard goes back to the link.
    const hide = () => menu.current?.hidePopover();
    addEventListener("scroll", hide, true);
    addEventListener("resize", hide);
    return () => {
      removeEventListener("scroll", hide, true);
      removeEventListener("resize", hide);
    };
  }, []);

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
