// What people are called: their own names, and the private nicknames that we give them.
import { type ReactNode, useState } from "react";
import { type Left, setMyName, setNickname } from "./api";
import { Ask } from "./Ask";
import { called } from "./words";

/** The app counts letters, which can take more than one place each. It says so if there are too many. */
const LONGEST = 64;

export function NameField({ label, value, focus, change }: {
  label: string;
  value: string;
  focus?: boolean;
  change: (name: string) => void;
}) {
  return (
    <label className="field">
      {label}
      <input
        value={value}
        maxLength={LONGEST}
        autoFocus={focus}
        autoComplete="off"
        spellCheck={false}
        dir="auto"
        onFocus={(event) => event.target.select()}
        onChange={(event) => change(event.target.value)}
      />
    </label>
  );
}

/** Asks for a name of something. With `none`, they can also leave it empty. */
export function NameAsk({ title, label = "Name, up to 32 letters", yes, first = "", none, can = true, go, done, children }: {
  title: string;
  label?: string;
  yes: string;
  first?: string;
  none?: boolean;
  /** False while it cannot be done, whatever they type. */
  can?: boolean;
  go: (name: string) => Promise<void>;
  done: () => void;
  children: ReactNode;
}) {
  const [name, setName] = useState(first);
  const ready = can && (none || name.trim() !== "") && name.trim() !== first;
  return (
    <Ask title={title} yes={yes} ready={ready} go={() => go(name.trim())} done={done}>
      <NameField label={label} value={name} change={setName} />
      {children}
    </Ask>
  );
}

/** `who` is someone to give a nickname, or nothing for their own name. */
export function NamePopup({ who, mine, done }: { who?: Left; mine: string | null; done: () => void }) {
  // As it was when they opened this, whatever that person calls themselves meanwhile.
  const [person] = useState(who);
  if (!person) {
    return (
      <NameAsk title="What should friends call you?" yes="Save" first={mine ?? ""} go={setMyName} done={done}>
        <p>Everyone in your group sees this name, also beside what you wrote before.</p>
      </NameAsk>
    );
  }
  return (
    <NameAsk
      title={`Nickname for ${called(person)}`}
      yes="Save"
      first={person.nicknamed ? person.name : ""}
      none={person.nicknamed}
      go={(name) => setNickname(person.id, name)}
      done={done}
    >
      <p>Only you see it.{person.nicknamed && " Leave it empty to go back to the name they chose."}</p>
      {person.chosen !== null && <p>They call themselves <b dir="auto">{person.chosen}</b>.</p>}
    </NameAsk>
  );
}

/** Beside a name that could be mistaken for someone else's. */
export const Unclear = ({ code }: { code: string }) => (
  <span className="unclear" title="Someone else has a name that looks like this one. The code shows who it is.">
    Similar name, check the code: <span className="code">{code}</span>
  </span>
);
