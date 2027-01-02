import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { changeSettings, getSettings, type Home, keepRunning, onChange, quit, type Settings } from "./api";
import { BackupSetting, type Kind } from "./Backup";
import { PassphraseSetting, type Way } from "./Lock";

/** In the place of the chat. */
export function SettingsPage({ home, note, saved, name, change: open, backUp, again, done }: {
  home?: Home;
  /** What just happened to the passphrase. */
  note: string;
  /** What came of the backup they just made. */
  saved: string;
  /** They want to change their name. */
  name: () => void;
  change: (way: Way) => void;
  backUp: (kind: Kind) => void;
  /** They want to use a new invite to this group. */
  again: () => void;
  done: () => void;
}) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [error, setError] = useState("");
  /** Only the answer to the last question counts, or an older one could undo a click. */
  const turn = useRef(0);
  /** How many changes are being saved. Until then, an answer could still be from before them. */
  const saving = useRef(0);

  async function read() {
    if (saving.current) return;
    const mine = ++turn.current;
    try {
      const now = await getSettings();
      if (mine === turn.current) setSettings(now);
    } catch (why) {
      if (mine === turn.current) setError(`${why}`);
    }
  }

  useEffect(() => {
    void read();
    // They can also be changed by the clock.
    const stop = onChange(() => void read()).catch(() => undefined);
    return () => void stop.then((end) => end?.());
  }, []);

  async function change(part: Partial<Settings>) {
    if (!settings) return;
    turn.current++;
    saving.current++;
    setSettings((now) => now && { ...now, ...part });
    setError("");
    try {
      await changeSettings(part);
    } catch (why) {
      setError(`This could not be saved: ${why}`);
    }
    saving.current--;
    void read();
  }

  const tick = (name: "on" | "sound", words: string) => (
    <label>
      <input type="checkbox" checked={settings![name]} onChange={(e) => void change({ [name]: e.target.checked })} />
      <span>{words}</span>
    </label>
  );
  function pick<K extends "shows" | "on_x">(name: K, value: Settings[K], words: string, more?: ReactNode) {
    return (
      <label>
        <input
          type="radio"
          name={name}
          checked={settings![name] === value}
          onChange={() => void change({ [name]: value })}
        />
        <span>
          {words}
          {more && <span className="role">{more}</span>}
        </span>
      </label>
    );
  }

  return (
    <section className="panel settings" aria-labelledby="settings">
      <header>
        <h2 id="settings">Settings</h2>
        <button className="plain" autoFocus onClick={done}>
          Back to chat
        </button>
      </header>
      <p className="error" role="alert">
        {error}
      </p>
      {settings && (
        <>
          <fieldset>
            <legend>Notifications</legend>
            {tick("on", "Tell me about new messages")}
            {tick("sound", "Play a sound")}
          </fieldset>
          <fieldset>
            <legend>What a pop-up shows</legend>
            {pick("shows", "nothing", "Only that there is a new message")}
            {pick("shows", "who", "Who sent it and where", "Windows may keep a copy of the name outside the app.")}
            {pick(
              "shows",
              "message",
              "The message too",
              "Anyone near your screen can read it, and Windows may keep a copy outside the app.",
            )}
          </fieldset>
          <fieldset>
            <legend>When I click the X</legend>
            {pick("on_x", "keep", "Keep running by the clock")}
            {pick("on_x", "quit", "Quit Tetherless", "You get no messages or notifications until you open it again.")}
          </fieldset>
        </>
      )}
      {home?.group === "unknown" ? (
        <p>{home.problem}</p>
      ) : (
        // Not before the rest, which would push it away from under the mouse.
        home && (settings || error) && (
          <>
            {home.group === "in" && (
              <fieldset>
                <legend>Your name</legend>
                <div className="line">
                  <p dir="auto">{home.my_name ?? "Your friends see you as a code."}</p>
                  <div className="row">
                    <button className="plain" onClick={name}>
                      {home.my_name === null ? "Choose a name" : "Edit name"}
                    </button>
                  </div>
                </div>
              </fieldset>
            )}
            <PassphraseSetting home={home} note={note} open={open} />
            {home.group === "in" && <BackupSetting home={home} note={saved} open={backUp} />}
            <fieldset>
              <legend>Can't reach anyone?</legend>
              <div className="line">
                <p>You may have been removed while your PC was off. A new invite to this group sorts it out.</p>
                <div className="row">
                  <button className="plain" onClick={again}>
                    Use a new invite
                  </button>
                </div>
              </div>
            </fieldset>
          </>
        )
      )}
    </section>
  );
}

/** The first time they click the X. */
export function KeepRunning({ done }: { done: () => void }) {
  const box = useRef<HTMLDialogElement>(null);
  const [error, setError] = useState("");
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  // It goes away first, or it would still be there when they open the window again.
  const then = (work: () => Promise<void>) => void work().then(done, (why) => setError(`${why}`));

  return (
    <dialog ref={box} className="card" aria-labelledby="keeping" onClose={done}>
      <h1 id="keeping">Tetherless will keep running</h1>
      <p>The window closes, but you still get messages. Find Tetherless by the clock, or behind the small arrow there.</p>
      <p className="soft">You see this once. You can change it in Settings.</p>
      <p className="error" role="alert">
        {error}
      </p>
      <div className="row">
        <button className="main" autoFocus onClick={() => then(keepRunning)}>
          OK
        </button>
        <button className="plain" onClick={() => then(quit)}>
          Quit instead
        </button>
      </div>
    </dialog>
  );
}
