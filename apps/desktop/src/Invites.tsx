import { useLayoutEffect, useRef, useState } from "react";
import { cancelInvite, copyInvite, forgetInvite, type Invite, type Made } from "./api";
import { until } from "./words";

const NOT_COPIED = "It could not be copied. Another program may be using the clipboard, so try again.";

/** Shown once, right after making an invite. Its text is in the app, and never in this page. */
export function InvitePopup({ made, done }: { made: Made; done: () => void }) {
  const box = useRef<HTMLDialogElement>(null);
  const [copied, setCopied] = useState(made.copied);
  const [again, setAgain] = useState(false);
  const [error, setError] = useState(made.copied ? "" : NOT_COPIED);
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    // However it goes away. Closing it first gives the keyboard back to where it was.
    return () => {
      dialog?.close();
      void forgetInvite(made.id).catch(() => {});
    };
  }, [made.id]);

  async function copy() {
    setAgain(false);
    try {
      const worked = await copyInvite(made.id);
      setError(worked ? "" : NOT_COPIED);
      setAgain(worked);
      if (worked) setCopied(true);
    } catch (why) {
      setError(`${why}`);
    }
  }

  return (
    <dialog ref={box} className="card" aria-labelledby="made" onClose={done}>
      <h1 id="made">{copied ? "Invite copied" : "Invite made"}</h1>
      <p>Send it privately to one person. Whoever uses it first gets in.</p>
      <p>Works once, for one person, until {until(made.expires)}.</p>
      <p>Keep Tetherless open until they have joined, because your app is what lets them in.</p>
      <p className="error" role="alert">
        {error}
      </p>
      <div className="row">
        <button className="main" autoFocus onClick={() => box.current?.close()}>
          Done
        </button>
        <button className="plain" onClick={() => void copy()}>
          {copied ? "Copy again" : "Copy"}
        </button>
        <button
          className="plain"
          onClick={() => cancelInvite(made.id).then(() => box.current?.close(), (why) => setError(`${why}`))}
        >
          Cancel this invite
        </button>
      </div>
      <p className="ok" role="status">
        {again && "Copied."}
      </p>
    </dialog>
  );
}

/** Under the members, for those who may invite people. */
export function Invites({ invites, make, changed }: {
  invites: Invite[];
  make: () => Promise<void>;
  changed: () => void;
}) {
  const [error, setError] = useState("");
  const busy = useRef(false);

  async function run(work: () => Promise<void>) {
    if (busy.current) return;
    busy.current = true;
    setError("");
    try {
      await work();
    } catch (why) {
      setError(`${why}`);
    } finally {
      busy.current = false;
    }
  }

  return (
    <div className="invites">
      <button className="main" onClick={() => void run(make)}>
        Invite someone
      </button>
      <p className="error" role="alert">
        {error}
      </p>
      {invites.length > 0 && <h2>Unused invites</h2>}
      <ul>
        {invites.map((invite) => (
          <li key={invite.id}>
            <span>Invite {invite.number}</span>
            <span className="role">Works until {until(invite.expires)}</span>
            <button
              aria-label={`Cancel invite ${invite.number}`}
              onClick={() => void run(() => cancelInvite(invite.id).then(changed))}
            >
              Cancel
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
