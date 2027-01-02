import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";

/** What they can type in. Enter in a slider would say yes at once. */
const TYPED = "input:not([type=radio], [type=checkbox], [type=range])";

/**
 * A question in front of the window. Nothing happens before they say yes, and it stays until that
 * worked. `ready` is false while there is nothing to say yes to.
 */
export function Ask({ title, yes, deletes, ready = true, go, done, children }: {
  title: string;
  yes: string;
  deletes?: boolean;
  ready?: boolean;
  go: () => Promise<void>;
  done: () => void;
  children: ReactNode;
}) {
  const box = useRef<HTMLDialogElement>(null);
  const no = useRef<HTMLButtonElement>(null);
  /** The app is doing it, and they have to hear if that fails. */
  const working = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    // Enter alone must not do anything, unless they have to type first.
    (dialog?.querySelector<HTMLElement>(TYPED) ?? no.current)?.focus();
    return () => dialog?.close();
  }, []);

  // The button they pressed was off meanwhile, which left the keyboard nowhere.
  useEffect(() => {
    const dialog = box.current;
    if (!error || busy || dialog?.querySelector(":focus")) return;
    (dialog?.querySelector<HTMLElement>(TYPED) ?? no.current)?.focus();
  }, [error, busy]);

  // The same if it can no longer be done.
  useEffect(() => {
    if (!ready && !box.current?.querySelector(":focus")) no.current?.focus();
  }, [ready]);

  async function run() {
    if (working.current) return;
    working.current = true;
    setBusy(true);
    setError("");
    try {
      await go();
      working.current = false;
      box.current?.close();
    } catch (why) {
      working.current = false;
      setError(`${why}`);
      setBusy(false);
    }
  }

  return (
    <dialog
      ref={box}
      className="card"
      aria-labelledby="question"
      // The browser would obey a second Escape, whatever `onCancel` says.
      onKeyDown={(event) => working.current && event.key === "Escape" && event.preventDefault()}
      onCancel={(event) => working.current && event.preventDefault()}
      onClose={() => (working.current ? box.current?.showModal() : done())}
    >
      <h1 id="question">{title}</h1>
      <form
        // In a choice between two things, Enter would otherwise say yes to the whole question.
        onKeyDown={(event) => {
          const at = event.target;
          if (event.key === "Enter" && at instanceof HTMLInputElement && !at.matches(TYPED)) event.preventDefault();
        }}
        onSubmit={(event) => {
          event.preventDefault();
          if (ready) void run();
        }}
      >
        {children}
        <p className="error" role="alert">
          {error}
        </p>
        <div className="row">
          <button className={deletes ? "main deletes" : "main"} disabled={busy || !ready}>
            {yes}
          </button>
          <button ref={no} type="button" className="plain" disabled={busy} onClick={() => box.current?.close()}>
            Cancel
          </button>
        </div>
      </form>
    </dialog>
  );
}
