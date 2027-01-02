import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { changeSettings, getSettings, type Home, keepRunning, type Look, onChange, quit, type Settings, startWithWindows } from "./api";
import { BackupSetting, type Kind } from "./Backup";
import { LeaveSetting } from "./Leave";
import { PassphraseSetting, type Way } from "./Lock";
import { PictureSetting } from "./Picture";

/** In the place of the chat. */
export function SettingsPage({ home, look, restyle, unsaved, note, saved, name, change: open, backUp, again, leave, done }: {
  home?: Home;
  /** How the window looks now, which may not be saved yet. */
  look: Look | null;
  restyle: (part: Partial<Look>) => void;
  /** Why that could not be saved. */
  unsaved: string;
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
  /** They want to leave the group, or delete it. */
  leave: () => void;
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

  const change = (part: Partial<Settings>) => save(part, () => changeSettings(part));

  async function save(part: Partial<Settings>, work: () => Promise<void>) {
    if (!settings) return;
    turn.current++;
    saving.current++;
    setSettings((now) => now && { ...now, ...part });
    setError("");
    try {
      await work();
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
  function pick<K extends "shows" | "on_x" | "colours">(name: K, value: Settings[K], words: string, more?: ReactNode) {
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
        {error || unsaved}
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
          {settings.starts !== null && (
            <fieldset>
              <legend>When I turn on my PC</legend>
              <label>
                <input
                  type="checkbox"
                  checked={settings.starts}
                  onChange={({ target: { checked } }) => void save({ starts: checked }, () => startWithWindows(checked))}
                />
                <span>
                  Start Tetherless with Windows
                  <span className="role">
                    {home?.passphrase.on
                      ? "It asks for your passphrase first. Until you type it, you get no messages."
                      : "It starts by the clock, without opening its window."}
                  </span>
                </span>
              </label>
            </fieldset>
          )}
          <fieldset>
            <legend>Colours</legend>
            {pick("colours", "windows", "The same as Windows")}
            {pick("colours", "light", "Always light")}
            {pick("colours", "dark", "Always dark")}
          </fieldset>
          {look && (
            <fieldset>
              <legend>Background</legend>
              <label>
                <input
                  type="radio"
                  name="background"
                  checked={look.background === "dunes"}
                  onChange={() => restyle({ background: "dunes" })}
                />
                <span>Dunes</span>
              </label>
              <label>
                <input
                  type="radio"
                  name="background"
                  checked={look.background === "plain"}
                  onChange={() => restyle({ background: "plain" })}
                />
                <span>None</span>
              </label>
              <label className={look.background === "plain" ? "slider off" : "slider"}>
                <span>Dim it</span>
                <input
                  type="range"
                  min="0"
                  max="80"
                  step="5"
                  aria-valuetext={`${look.dim} percent`}
                  disabled={look.background === "plain"}
                  value={look.dim}
                  onChange={(e) => restyle({ dim: Number(e.target.value) })}
                />
              </label>
            </fieldset>
          )}
          {look && (
            <fieldset>
              <legend>Member list</legend>
              <label>
                <input type="checkbox" checked={look.members} onChange={(e) => restyle({ members: e.target.checked })} />
                <span>Show it beside the chat</span>
              </label>
            </fieldset>
          )}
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
            {home.group === "in" && <PictureSetting me={home.people.find((one) => one.you)} />}
            <PassphraseSetting home={home} note={note} open={open} />
            {home.group === "in" && <BackupSetting home={home} note={saved} open={backUp} />}
            {home.group === "in" && <fieldset>
              <legend>Can't reach anyone?</legend>
              <div className="line">
                <p>You may have been removed while your PC was off. A new invite to this group sorts it out.</p>
                <div className="row">
                  <button className="plain" onClick={again}>
                    Use a new invite
                  </button>
                </div>
              </div>
            </fieldset>}
            {home.group === "in" && <LeaveSetting home={home} leave={leave} />}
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
