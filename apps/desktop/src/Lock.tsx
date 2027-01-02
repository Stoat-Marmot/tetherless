import { type FormEvent, type KeyboardEvent, type ReactNode, type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { blank, changePassphrase, checkBackup, fit, type Home, makeProfile, onGrowing, pickBackup, restore, startAgain, unlock } from "./api";

export const SHORTEST = 8;

const OWNER = {
  /** They set a passphrase. */
  is: ["You own this group", "If you forget your passphrase, the group has no owner for good."],
  /** They make a group, and have a passphrase. */
  becomes: ["You will own this group", "If you forget your passphrase, the group has no owner for good."],
  /** They save a backup or move, and the group has no admin. */
  alone: ["Choose an admin first", "Only an admin can let you in on another PC. Without one, the group has no owner for good if this PC is lost."],
  /** They delete the profile. While it is locked, the app cannot know whether they are the owner. */
  maybe: ["Do you own your group?", "If you delete this profile, the group has no owner for good."],
};

/**
 * This harms the whole group, so it comes first and looks like nothing else on the page. Once there
 * can be a successor, it should ask them to choose one first.
 */
export function OwnerWarning({ who }: { who: keyof typeof OWNER }) {
  const [title, why] = OWNER[who];
  return (
    <div className="danger">
      <b>{title}</b>
      <p>{why} Nobody can take over yet.</p>
    </div>
  );
}

function Field({ label, value, set, error, first, type = "password" }: {
  label: string;
  value: string;
  set: (text: string) => void;
  error: string;
  first?: boolean;
  type?: "password" | "text";
}) {
  return (
    <label className="field">
      {label}
      <input
        type={type}
        autoComplete="off"
        spellCheck={false}
        autoFocus={first}
        aria-describedby="why"
        aria-invalid={!!error}
        value={value}
        onChange={(event) => set(event.target.value)}
      />
    </label>
  );
}

/** Runs one thing at a time, and says why it did not work. */
export function useWork() {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  async function run(work: () => Promise<void>) {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setError("");
    try {
      await work();
    } catch (why) {
      setError(`${why}`);
    } finally {
      running.current = false;
      setBusy(false);
    }
  }
  return { error, setError, busy, run };
}

/** What is wrong with a new passphrase, or nothing. */
export function wrong(first: string, second: string) {
  if ([...first].length < SHORTEST) return `Use at least ${SHORTEST} characters.`;
  return first === second ? "" : "The two don't match. Type both again.";
}

const LOCKED = [
  ["If you forget it, nobody can reset it.", "You lose this profile and would need a new invite."],
  ["No messages or notifications", "arrive until you type it, also when Tetherless starts with Windows."],
];

export function Facts({ of = LOCKED }: { of?: string[][] }) {
  return (
    <ul className="facts">
      {of.map(([first, rest]) => (
        <li key={first}>
          <b>{first}</b> {rest}
        </li>
      ))}
    </ul>
  );
}

const Problem = ({ text }: { text: string }) => (
  <p className="error" id="why" role="alert">
    {text}
  </p>
);

type Step = "ask" | "make" | "open" | "forgot" | "wipe" | "backup";

const WIDTH = 480;

/** Before the profile is open: a new user may choose a passphrase, and later has to type it. */
export function Lock({ home, failed, backup, leave, opening, done }: {
  home: Home;
  failed: string;
  /** They said already that they have a backup. */
  backup: boolean;
  /** They go back to the profile that is open, which a backup would replace. */
  leave: () => void;
  opening: RefObject<boolean>;
  done: () => void;
}) {
  /** It is in front of an open profile, in the large window. */
  const [whole] = useState(!home.asks);
  const begin: Step = home.passphrase.always ? "make" : "ask";
  const [step, setStep] = useState<Step>(home.asks === "passphrase" ? "open" : backup ? "backup" : begin);
  /** The name of the backup they chose, and its passphrase once that was right. */
  const [file, setFile] = useState("");
  const [its, setIts] = useState<string>();
  const [wants, setWants] = useState(false);
  const [text, setText] = useState("");
  const [again, setAgain] = useState("");
  const work = useWork();
  const { setError, busy, run } = work;
  const error = work.error || failed;
  /** The profile is open and the window grows, so this page is only waiting for the chat. */
  const [grown, setGrown] = useState(false);
  useEffect(() => {
    const stop = onGrowing(() => {
      flushSync(() => setGrown(true));
      // By the second one, it was drawn without the question.
      requestAnimationFrame(() => requestAnimationFrame(() => void blank(matchMedia("(prefers-reduced-motion: reduce)").matches)));
    }).catch(() => undefined);
    return () => void stop.then((end) => end?.());
  }, []);
  const card = useRef<HTMLElement>(null);

  // The window is only as large as this page.
  useEffect(() => {
    const form = card.current?.firstElementChild;
    if (!form) return;
    const ask = () => {
      const real = (size: number) => Math.ceil(size * devicePixelRatio);
      // It is rounded, and a part of a dot too few brings two scrollbars.
      if (card.current) void fit(real(WIDTH), real(card.current.scrollHeight + 1));
    };
    const watch = new ResizeObserver(ask);
    watch.observe(form);
    // It cannot change while it is minimised.
    window.addEventListener("resize", ask);
    return () => {
      watch.disconnect();
      window.removeEventListener("resize", ask);
    };
  }, [step]);

  function go(to: Step) {
    if (to === "backup" || step === "backup") setIts(undefined);
    setError("");
    setText("");
    setAgain("");
    setStep(to);
  }

  /** What was typed stays only as long as it is needed. */
  async function finish(work: Promise<void>) {
    opening.current = true;
    try {
      await work;
    } catch (why) {
      setGrown(false);
      throw why;
    } finally {
      opening.current = false;
      done();
      setText("");
      setAgain("");
    }
  }

  const make = (passphrase: string | null) => (its === undefined ? makeProfile(passphrase) : restore(its, passphrase));

  function submit(event: FormEvent) {
    event.preventDefault();
    if (step === "backup") {
      if (!file) return setError("Choose the file first.");
      if (!text) return setError("Type the passphrase of the backup first.");
      return void run(async () => {
        await checkBackup(text);
        go(begin);
        setIts(text);
      });
    }
    if (step === "ask" && wants) return go("make");
    if (step === "ask") return void run(() => finish(make(null)));
    if (step === "make") {
      const why = wrong(text, again);
      return why ? setError(why) : void run(() => finish(make(text)));
    }
    if (step === "open") return void (text ? run(() => finish(unlock(text))) : setError("Type your passphrase first."));
    if (step === "forgot") return go("open");
    void run(() => finish(startAgain(text)));
  }

  const buttons = (words: string, more?: ReactNode, className = "main") => (
    <div className="row">
      <button className={className} disabled={busy} autoFocus={step === "forgot"}>
        {words}
      </button>
      {more}
    </div>
  );
  const other = (to: Step, words: string) => (
    <button type="button" className="plain" disabled={busy} onClick={() => go(to)}>
      {words}
    </button>
  );
  const choice = (yes: boolean, words: string, more: string) => (
    <label>
      <input type="radio" name="wants" autoFocus={wants === yes} checked={wants === yes} onChange={() => setWants(yes)} />
      <span>
        {words}
        <span className="role">{more}</span>
      </span>
    </label>
  );

  const old = (
    <button type="button" className="link-button" disabled={busy} onClick={() => go("backup")}>
      I have a backup
    </button>
  );

  const steps: Record<Step, () => ReactNode> = {
    ask: () => (
      <>
        <h1>Do you want a passphrase?</h1>
        <p>
          Windows already locks your messages to your Windows account. A passphrase is an extra lock that you type each
          time Tetherless opens.
        </p>
        <fieldset>
          {choice(false, "No, Windows is enough", "Right for most people. You can turn it on later in Settings.")}
          {choice(true, "Yes, add a passphrase", "For a shared PC, or if someone else knows your Windows password.")}
        </fieldset>
        <Problem text={error} />
        {buttons(busy ? "Opening…" : "Continue", its !== undefined && other("backup", "Back"))}
        {its === undefined && old}
      </>
    ),
    make: () => (
      <>
        <h1>Choose a passphrase</h1>
        <Facts />
        <New {...{ text, setText, again, setAgain, error }} first />
        {buttons(busy ? "Setting it…" : "Set passphrase", !home.passphrase.always ? other("ask", "Back") : its !== undefined && other("backup", "Back"))}
        {home.passphrase.always && its === undefined && old}
      </>
    ),
    backup: () => (
      <>
        <h1>Use a backup</h1>
        <p>
          You get your messages and your place in the group back. If you still have the old PC, Tetherless stops there.
        </p>
        {!home.asks && <p className="soft">It takes the place of the empty profile on this PC.</p>}
        <div className="line">
          <p className="file" dir="auto">{file || "No file chosen."}</p>
          <button
            type="button"
            className="plain"
            autoFocus
            disabled={busy}
            onClick={() =>
              void run(async () => {
                const name = await pickBackup(false);
                if (name !== null) setFile(name);
              })
            }
          >
            Choose file
          </button>
        </div>
        <Field label="Passphrase of the backup" value={text} set={setText} error={error} />
        <Problem text={error} />
        {buttons(busy ? "Checking…" : "Continue", home.asks ? other(begin, "Back") : (
          <button type="button" className="plain" disabled={busy} onClick={leave}>
            Back
          </button>
        ))}
      </>
    ),
    open: () => (
      <>
        <h1>Type your passphrase</h1>
        <Field label="Passphrase" value={text} set={setText} error={error} first />
        <Problem text={error} />
        {buttons(busy ? "Opening…" : "Open")}
        <button type="button" className="link-button" disabled={busy} onClick={() => go("forgot")}>
          I forgot it
        </button>
      </>
    ),
    forgot: () => (
      <>
        <h1>It can't be reset</h1>
        <p>Nobody can open this profile without its passphrase, not even us. Keep trying if you might remember it.</p>
        <p>Otherwise you can delete this profile and start again.</p>
        {buttons("Try again", other("wipe", "Delete and start again"))}
      </>
    ),
    wipe: () => (
      <>
        <h1>Delete this profile?</h1>
        <OwnerWarning who="maybe" />
        <ul className="facts">
          <li>
            <b>This can't be undone.</b> All its messages are deleted from this PC.
          </li>
          <li>You need a new invite, and friends have to check your code again.</li>
          <li>The group still lists the old you until the owner or an admin removes it.</li>
          <li>Copies you made elsewhere, and messages your friends have, are not deleted.</li>
        </ul>
        <Field label="Type DELETE to confirm" type="text" value={text} set={setText} error={error} first />
        <Problem text={error} />
        {buttons(busy ? "Deleting…" : "Delete for good", other("open", "Cancel"), "main deletes")}
      </>
    ),
  };
  return (
    <div className={whole ? "start" : "start small"}>
      <section className={["card", whole ? "panel" : grown && !error && "grown"].filter(Boolean).join(" ")} key={step} ref={card}>
        <form onSubmit={submit}>{steps[step]()}</form>
      </section>
    </div>
  );
}

export function New({ text, setText, again, setAgain, error, label = "New passphrase", first }: {
  text: string;
  setText: (text: string) => void;
  again: string;
  setAgain: (text: string) => void;
  error: string;
  label?: string;
  first?: boolean;
}) {
  return (
    <>
      <Field label={label} value={text} set={setText} error={error} first={first} />
      <Field label="Type it again" value={again} set={setAgain} error={error} />
      <p className="soft">At least {SHORTEST} characters. Four or five random words work well.</p>
      <Problem text={error} />
    </>
  );
}

const WAYS = {
  on: { title: "Turn on the passphrase", act: "Turn on", done: "Passphrase turned on." },
  change: { title: "Change the passphrase", act: "Change", done: "Passphrase changed." },
  off: { title: "Turn off the passphrase?", act: "Turn off", done: "Passphrase turned off." },
};
export type Way = keyof typeof WAYS;

/**
 * In front of everything, and not part of the settings: those can close while this is still busy, and
 * then nobody would hear that it failed. `close` gets what to tell them, if it worked.
 */
export function ChangePassphrase({ way, home, working, close }: {
  way: Way;
  home?: Home;
  /** Says whether it is busy, and must stay. */
  working: RefObject<boolean>;
  close: (note?: string) => void;
}) {
  const owner = home?.people.some((person) => person.you && person.role === "owner");
  const box = useRef<HTMLDialogElement>(null);
  const [current, setCurrent] = useState("");
  const [text, setText] = useState("");
  const [again, setAgain] = useState("");
  const { error, setError, busy, run } = useWork();
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);

  function submit(event: FormEvent) {
    event.preventDefault();
    if (way !== "on" && !current) return setError("Type your current passphrase first.");
    const why = way === "off" ? "" : wrong(text, again);
    if (why) return setError(why);
    void run(async () => {
      working.current = true;
      try {
        await changePassphrase(way === "on" ? null : current, way === "off" ? null : text);
      } finally {
        working.current = false;
      }
      close(WAYS[way].done);
    });
  }

  return (
    <dialog
      ref={box}
      className="card"
      aria-labelledby="passphrase"
      // It cannot be stopped halfway. The browser would obey a second Escape, whatever `onCancel` says.
      onKeyDown={(event: KeyboardEvent) => working.current && event.key === "Escape" && event.preventDefault()}
      onCancel={(event) => working.current && event.preventDefault()}
      onClose={() => (working.current ? box.current?.showModal() : close())}
    >
      <form onSubmit={submit}>
        <h1 id="passphrase">{WAYS[way].title}</h1>
        {way !== "off" && owner && <OwnerWarning who="is" />}
        {way !== "off" && <Facts />}
        {way === "off" && (
          <p>Tetherless will open without asking. Windows still locks your messages to your account.</p>
        )}
        {way !== "on" && <Field label="Current passphrase" value={current} set={setCurrent} error={error} first />}
        {way === "off" ? <Problem text={error} /> : <New {...{ text, setText, again, setAgain, error }} first={way === "on"} />}
        <p className="soft" role="status">
          {busy
            ? "Locking your messages with a new key. Keep Tetherless open…"
            : "Your messages are locked again with a new key. None are lost, but it can take a while if you have many."}
        </p>
        <div className="row">
          <button className="main" disabled={busy}>
            {WAYS[way].act}
          </button>
          <button type="button" className="plain" disabled={busy} onClick={() => close()}>
            Cancel
          </button>
        </div>
      </form>
    </dialog>
  );
}

/** In the settings. */
export function PassphraseSetting({ home, note, open }: { home: Home; note: string; open: (way: Way) => void }) {
  const { on, always } = home.passphrase;
  const button = (way: Way, words: string) => (
    <button className="plain" onClick={() => open(way)}>
      {words}
    </button>
  );
  return (
    <fieldset>
      <legend>Passphrase</legend>
      <div className="line">
        <p>
          {on ? "On. You type it each time Tetherless opens." : "Off. Windows locks your messages to your account."}
        </p>
        <div className="row">
          {!on && button("on", "Turn on")}
          {on && button("change", "Change")}
          {on && !always && button("off", "Turn off")}
        </div>
      </div>
      <p className="ok" role="status">
        {note}
      </p>
    </fieldset>
  );
}
