import { useEffect, useId, useRef, useState } from "react";

/** A small button that opens a list of what they can do. `label` is for someone who hears the window. */
export function Menu<T extends string>({ label, choices, pick }: {
  label: string;
  choices: { key: T; words: string }[];
  pick: (key: T) => void;
}) {
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);

  // The browser closes it on Escape or a click elsewhere. If the list moves, its button may be gone.
  useEffect(() => {
    if (!open) return;
    const hide = () => menu.current?.hidePopover();
    // The chat also scrolls, with each new message.
    const moved = (event: Event) => event.target instanceof Node && event.target.contains(button.current) && hide();
    addEventListener("scroll", moved, true);
    addEventListener("resize", hide);
    return () => {
      removeEventListener("scroll", moved, true);
      removeEventListener("resize", hide);
    };
  }, [open]);

  return (
    <>
      <button ref={button} className="more" popoverTarget={id} aria-expanded={open} aria-label={label}>
        <span aria-hidden="true">···</span>
      </button>
      <div
        ref={menu}
        id={id}
        popover="auto"
        className="menu"
        onToggle={(event) => {
          const opened = event.newState === "open";
          setOpen(opened);
          if (opened) menu.current?.querySelector("button")?.focus();
        }}
      >
        {choices.map(({ key, words }) => (
          <button
            key={key}
            className={key}
            onClick={() => {
              // First, so that the keyboard goes back to the button that opened it.
              menu.current?.hidePopover();
              button.current?.focus();
              pick(key);
            }}
          >
            {words}
          </button>
        ))}
      </div>
    </>
  );
}
