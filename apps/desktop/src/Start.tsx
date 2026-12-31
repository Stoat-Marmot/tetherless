import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { deleteGroup, type Home, join, makeGroup, stopJoining } from "./api";
import { OwnerWarning } from "./Lock";
import { day } from "./words";

type Step = "start" | "sure" | "delete" | "join" | "joining";

/** What someone sees while they are in no group, also after they were removed from one. */
export function Start({ home, failed, again, done }: {
  home: Home;
  failed: string;
  /** They came from the settings to use an invite to the group that they are in. */
  again: boolean;
  /** They made a group or are in one, or what was left of the old one is gone. Or they went back. */
  done: (joined?: boolean) => void;
}) {
  const removed = home.group === "removed";
  const [step, setStep] = useState<Step>(again ? "join" : "start");
  const [text, setText] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const joining = useRef(false);
  useEffect(
    () => () => {
      if (joining.current) void stopJoining().catch(() => {});
    },
    [],
  );

  function go(to: Step) {
    setError("");
    setStep(to);
  }

  async function run(work: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await work();
      done();
    } catch (why) {
      setError(`${why}`);
      setBusy(false);
    }
  }

  async function ask(event: FormEvent) {
    event.preventDefault();
    if (joining.current) return;
    if (!text.trim()) return setError("Paste an invite first.");
    joining.current = true;
    go("joining");
    try {
      if (await join(text)) return done(true);
      setStep("join");
    } catch (why) {
      setStep("join");
      setError(`${why}`);
    } finally {
      joining.current = false;
    }
  }

  const problem = (
    <p className="error" id="why" role="alert">
      {error || failed}
    </p>
  );
  const steps: Record<Step, () => ReactNode> = {
    start: () => (
      <>
        {removed ? (
          <>
            <h1>You were removed from the group</h1>
            <p className="soft">
              Its messages are hidden, and will be deleted from this PC
              {home.deletes_at !== null && ` between ${day(home.deletes_at)} and ${day(home.deletes_at + 7 * 86400)}`}. If you
              are let back in before then, you get them back.
            </p>
          </>
        ) : (
          <>
            <h1>Welcome to Tetherless</h1>
            <p className="soft">You are not in a group yet.</p>
          </>
        )}
        {problem}
        <button className="pick" autoFocus onClick={() => go("join")}>
          <b>Join a group</b>
          <span className="soft">{removed ? "Come back with a new invite. You keep your old messages." : "A friend sent you an invite."}</span>
        </button>
        <button className="pick" onClick={() => go(removed ? "delete" : "sure")}>
          <b>Make a group</b>
          <span className="soft">
            {removed ? "Delete the old messages first." : "You become its owner and invite your friends."}
          </span>
        </button>
        {removed && (
          <div className="row">
            <button className="plain" onClick={() => go("delete")}>
              Delete now
            </button>
          </div>
        )}
      </>
    ),
    delete: () => (
      <>
        <h1>Delete the old messages now?</h1>
        <p>Everything from the group you were removed from is deleted from this PC. This cannot be undone.</p>
        <p className="soft">
          You stay the same person, so they can still invite you back. After this, you can also make or join another group.
        </p>
        {problem}
        <div className="row">
          <button className="main" onClick={() => void run(deleteGroup)}>
            Delete now
          </button>
          <button className="plain" autoFocus onClick={() => go("start")}>
            Back
          </button>
        </div>
      </>
    ),
    sure: () => (
      <>
        <h1>Make a new group?</h1>
        {home.passphrase.on && <OwnerWarning who="becomes" />}
        <p>You will be its owner, and the only person in it until you invite someone.</p>
        <p className="soft">If a friend already has a group, go back and choose Join a group instead.</p>
        {problem}
        <div className="row">
          <button className="main" autoFocus onClick={() => void run(makeGroup)}>
            Make the group
          </button>
          <button className="plain" onClick={() => go("start")}>
            Back
          </button>
        </div>
      </>
    ),
    join: () => (
      <form onSubmit={(event) => void ask(event)}>
        <h1>{again ? "Use a new invite" : "Join a group"}</h1>
        {again && <p className="soft">Ask someone in your group for one. If you were removed, this lets you back in.</p>}
        <label htmlFor="invite">Paste the invite your friend sent you.</label>
        <textarea
          id="invite"
          autoFocus
          autoComplete="off"
          spellCheck={false}
          aria-describedby="why"
          value={text}
          onChange={(event) => {
            setText(event.target.value);
            setError("");
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter") void ask(event);
          }}
        />
        {problem}
        <p className="soft">Your friend needs to have Tetherless open while you join.</p>
        {!home.on_relay && <p className="soft">You are not connected to a relay yet, and joining needs one.</p>}
        <div className="row">
          <button className="main">Join</button>
          <button type="button" className="plain" onClick={() => (again ? done() : go("start"))}>
            Back
          </button>
        </div>
      </form>
    ),
    joining: () => (
      <>
        <h1>Joining…</h1>
        <p role="status">Asking your friend's app to let you in. This can take up to a minute.</p>
        <div className="row">
          <button className="plain" autoFocus onClick={() => void stopJoining()}>
            Stop
          </button>
        </div>
      </>
    ),
  };
  return (
    <div className="start">
      <section className="panel card" key={step}>
        {steps[step]()}
      </section>
    </div>
  );
}
