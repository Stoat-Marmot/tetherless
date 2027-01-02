import { type FormEvent, type KeyboardEvent, type RefObject, useLayoutEffect, useRef, useState } from "react";
import { type Home, pickBackup, saveBackup, goOnHere } from "./api";
import { Facts, New, OwnerWarning, useWork, wrong } from "./Lock";
import { day } from "./words";

const KINDS = {
  save: { title: "Save a backup", act: "Choose a place and save", done: "Backup saved." },
  move: { title: "Move to another PC", act: "Save the file and stop here", done: "" },
};
export type Kind = keyof typeof KINDS;

/** Today here, for the name of the file. */
function today() {
  const now = new Date();
  return [now.getFullYear(), now.getMonth() + 1, now.getDate()].map((part) => `${part}`.padStart(2, "0")).join("-");
}

/** In front of everything. `close` gets what to tell them, if it worked. */
export function SaveBackup({ kind, home, working, close }: {
  kind: Kind;
  home?: Home;
  /** Says whether it is busy, and must stay. */
  working: RefObject<boolean>;
  close: (note?: string) => void;
}) {
  const box = useRef<HTMLDialogElement>(null);
  const [text, setText] = useState("");
  const [again, setAgain] = useState("");
  const [saving, setSaving] = useState(false);
  const { error, setError, busy, run } = useWork();
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);

  function submit(event: FormEvent) {
    event.preventDefault();
    const why = wrong(text, again);
    if (why) return setError(why);
    void run(async () => {
      working.current = true;
      try {
        if ((await pickBackup(true, today())) === null) return;
        setSaving(true);
        await saveBackup(text, kind === "move");
      } finally {
        setSaving(false);
        working.current = false;
      }
      close(KINDS[kind].done);
    });
  }

  return (
    <dialog
      ref={box}
      className="card"
      aria-labelledby="backup"
      // It cannot be stopped halfway. The browser would obey a second Escape, whatever `onCancel` says.
      onKeyDown={(event: KeyboardEvent) => working.current && event.key === "Escape" && event.preventDefault()}
      onCancel={(event) => working.current && event.preventDefault()}
      onClose={() => (working.current ? box.current?.showModal() : close())}
    >
      <form onSubmit={submit}>
        <h1 id="backup">{KINDS[kind].title}</h1>
        {home?.needs_admin && <OwnerWarning who="alone" />}
        {kind === "save" ? (
          <p>One file with your messages, contacts, settings and your place in the group. It stays where you put it.</p>
        ) : (
          <ol className="facts steps">
            <li>Save everything to one file, for example on a USB stick.</li>
            <li>Tetherless then stops on this PC, so that only one of them is used.</li>
            <li>On the other PC, open Tetherless and choose <b>I have a backup</b>.</li>
          </ol>
        )}
        <Facts
          of={[
            ["Nobody can reset its passphrase.", "Without it, the file is useless."],
            ["Whoever has the file and its passphrase can be you.", "Keep both safe, and not together."],
            kind === "save"
              ? ["It has nothing from after today.", "Save a new one now and then."]
              : ["Your friends see that you moved.", "They don't learn anything about your PCs."],
          ]}
        />
        <New {...{ text, setText, again, setAgain, error }} label="Passphrase for this file" first />
        <p className="soft" role="status">
          {saving ? "Saving and checking the file. Keep Tetherless open…" : ""}
        </p>
        <div className="row">
          <button className="main" disabled={busy}>
            {KINDS[kind].act}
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
export function BackupSetting({ home, note, open }: { home: Home; note: string; open: (kind: Kind) => void }) {
  return (
    <fieldset>
      <legend>Backup and moving</legend>
      <div className="line">
        <p>
          {home.backed_up === null
            ? "No backup yet. If this PC breaks, you lose your messages and your place in the group."
            : `Last backup: ${day(home.backed_up)}.`}
        </p>
        <div className="row">
          <button className="plain" disabled={!home.can_back_up} onClick={() => open("save")}>
            Save a backup
          </button>
          <button className="plain" disabled={!home.can_back_up || home.needs_admin} onClick={() => open("move")}>
            Move to another PC
          </button>
        </div>
      </div>
      {home.needs_admin && (
        <p className="soft">
          You can't move yet. Only an admin can let you in on another PC, and your group has no admin who is staying. Make
          someone else an admin under Members first.
        </p>
      )}
      <p className="ok" role="status">
        {note}
      </p>
    </fieldset>
  );
}

/** In the place of everything else, once another copy of the profile is the one that counts. */
export function Moved({ home, failed, read, done }: {
  home: Home;
  failed: string;
  /** They only want to look at what is here. */
  read: () => void;
  done: () => void;
}) {
  const [sure, setSure] = useState(false);
  const { error, setError, busy, run } = useWork();
  const mine = home.stopped === "moved";
  const owner = home.people.some((person) => person.you && person.role === "owner");
  const go = () => void run(() => goOnHere().then(done));
  const ask = (yes: boolean) => {
    setError("");
    setSure(yes);
  };
  const problem = (
    <p className="error" role="alert">
      {error || failed}
    </p>
  );
  return (
    <div className="start">
      <section className="panel card" key={`${sure}`}>
        {sure ? (
          <>
            <h1>Use this PC instead?</h1>
            <p>The other PC stops, and your friends see that you moved again.</p>
            <p className="soft">
              What you wrote on the other PC may not show up here. Your friends' apps send you what they wrote meanwhile,
              if it is not too old.
            </p>
            {problem}
            <div className="row">
              <button className="main" disabled={busy} onClick={go}>
                Use this PC
              </button>
              <button className="plain" autoFocus disabled={busy} onClick={() => ask(false)}>
                Back
              </button>
            </div>
          </>
        ) : mine ? (
          <>
            <h1>Ready to move</h1>
            <p>
              On the other PC, open Tetherless and choose <b>I have a backup</b>. Tetherless has stopped on this PC, so
              that only one of them is used.
            </p>
            <p className="soft">Changed your mind? You can go on here until the other PC has taken over.</p>
            {problem}
            <div className="row">
              <button className="plain" disabled={busy} onClick={go}>
                Use this PC again
              </button>
              <button className="plain" disabled={busy} onClick={read}>
                Read old messages
              </button>
            </div>
          </>
        ) : (
          <>
            <h1>This profile has moved</h1>
            <p>It is used on another PC now, so Tetherless has stopped on this one.</p>
            <p>
              <b>If this wasn't you,</b> someone has your backup and its passphrase. Tell {owner ? "your friends" : "the owner of your group"}, but
              not in Tetherless.
            </p>
            {problem}
            <div className="row">
              <button className="plain" onClick={() => ask(true)}>
                Use this PC instead
              </button>
              <button className="plain" onClick={read}>
                Read old messages
              </button>
            </div>
          </>
        )}
      </section>
    </div>
  );
}
