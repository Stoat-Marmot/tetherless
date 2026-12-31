import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { changeMember, type MemberChange, type Person } from "./api";

const LINKS = {
  off: "Not connected",
  relay: "Connected through a relay",
  direct: "Connected directly",
};

const MENU = {
  promote: "Make admin",
  demote: "Take away admin role",
  remove: "Remove from group",
};

export function Picture({ name, small }: { name: string; small?: boolean }) {
  return (
    <span className={small ? "picture small" : "picture"} aria-hidden="true">
      {[...name][0]?.toUpperCase()}
    </span>
  );
}

export type Asked = { id: string; change: MemberChange };

export function Member({ person, ask }: { person: Person; ask: (change: MemberChange) => void }) {
  const about = [person.role, !person.you && !person.checked && "code not checked"].filter(Boolean).join(", ");
  const by = person.invited_by;
  return (
    <li>
      <Picture name={person.name} small />
      <div className="who">
        <div className="top">
          <span className="name">{person.name}</span>
          {person.can.length > 0 && <Menu person={person} ask={ask} />}
        </div>
        {!person.you && (
          <span className={`link ${person.link}`} role="img" title={LINKS[person.link]} aria-label={LINKS[person.link]}>
            <i />
            {person.link === "off" ? LINKS.off : person.ping === null ? "Connected" : `${person.ping} ms`}
          </span>
        )}
        {about && <span className="role about">{about}</span>}
        {by && <span className="role">Invited by {by === "You" ? "you" : by}</span>}
      </div>
    </li>
  );
}

function Menu({ person, ask }: { person: Person; ask: (change: MemberChange) => void }) {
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
      <button ref={button} className="more" popoverTarget={id} aria-expanded={open} aria-label={`Change ${person.name}`}>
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
        {person.can.map((change) => (
          <button
            key={change}
            className={change}
            onClick={() => {
              // First, so that the keyboard goes back to the button that opened it.
              menu.current?.hidePopover();
              button.current?.focus();
              ask(change);
            }}
          >
            {MENU[change]}
          </button>
        ))}
      </div>
    </>
  );
}

function words({ name, undoes }: Person, change: MemberChange) {
  const undone = `This also undoes recent changes to the group that your app cannot use. They may have added or removed someone.`;
  const also = undoes ? [undone] : [];
  switch (change) {
    case "promote":
      return {
        title: `Make ${name} an admin?`,
        facts: [
          "Admins can invite people and remove ordinary members.",
          "They cannot remove you or another admin.",
          "You can take this back at any time.",
        ],
        yes: "Make admin",
      };
    case "demote":
      return {
        title: `Take away ${name}\u2019s admin role?`,
        facts: [`${name} stays in the group, but can no longer invite or remove anyone.`, "All unused invites are cancelled.", ...also],
        yes: "Take away",
      };
    case "remove":
      return {
        title: `Remove ${name} from the group?`,
        facts: [
          `${name} cannot read anything that is sent once everyone\u2019s app knows about this.`,
          `${name} keeps the messages they already have.`,
          `All unused invites are cancelled, since ${name} may have one.`,
          "They can only come back with a new invite.",
          ...also,
        ],
        yes: "Remove",
      };
  }
}

/** Nothing happens to anyone before they say yes here. */
export function MemberPopup({ person, change, done }: { person: Person; change: MemberChange; done: () => void }) {
  const box = useRef<HTMLDialogElement>(null);
  const no = useRef<HTMLButtonElement>(null);
  /** The app is doing it, and they have to hear if that fails. */
  const working = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    // Enter alone must not remove anyone.
    no.current?.focus();
    return () => dialog?.close();
  }, []);
  const { title, facts, yes } = words(person, change);

  async function go() {
    working.current = true;
    setBusy(true);
    setError("");
    try {
      await changeMember(person.id, change, person.undoes);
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
      aria-labelledby="change"
      // The browser would obey a second Escape, whatever `onCancel` says.
      onKeyDown={(event) => working.current && event.key === "Escape" && event.preventDefault()}
      onCancel={(event) => working.current && event.preventDefault()}
      onClose={() => (working.current ? box.current?.showModal() : done())}
    >
      <h1 id="change">{title}</h1>
      <ul className="facts">
        {facts.map((fact) => (
          <li key={fact}>{fact}</li>
        ))}
      </ul>
      <p className="error" role="alert">
        {error}
      </p>
      <div className="row">
        <button className={change === "remove" ? "main deletes" : "main"} disabled={busy} onClick={() => void go()}>
          {yes}
        </button>
        <button ref={no} className="plain" disabled={busy} onClick={() => box.current?.close()}>
          Cancel
        </button>
      </div>
    </dialog>
  );
}
