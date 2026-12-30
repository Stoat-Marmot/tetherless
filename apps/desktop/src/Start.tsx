import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { type Home, join, makeGroup, stopJoining } from "./api";
import { OwnerWarning } from "./Lock";

type Step = "start" | "sure" | "join" | "joining";

/** What someone sees while they are in no group, and when they come back with a new invite. */
export function Start({ home, failed, done, back }: {
  home: Home;
  failed: string;
  /** They made a group or are in one. */
  done: () => void;
  /** Leaves this again, if they were in a group before. */
  back?: () => void;
}) {
  const [step, setStep] = useState<Step>(back ? "join" : "start");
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

  async function make() {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await makeGroup();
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
      if (await join(text)) return done();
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
        <h1>Welcome to Tetherless</h1>
        <p className="soft">You are not in a group yet.</p>
        {problem}
        <button className="pick" autoFocus onClick={() => go("join")}>
          <b>Join a group</b>
          <span className="soft">A friend sent you an invite.</span>
        </button>
        <button className="pick" onClick={() => go("sure")}>
          <b>Make a group</b>
          <span className="soft">You become its owner and invite your friends.</span>
        </button>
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
          <button className="main" autoFocus onClick={() => void make()}>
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
        <h1>Join a group</h1>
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
          <button type="button" className="plain" onClick={() => (back ? back() : go("start"))}>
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
