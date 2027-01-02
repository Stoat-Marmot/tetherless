// Comparing safety numbers, so that people know that nobody is posing as a friend.
import { useLayoutEffect, useRef, useState } from "react";
import { type Person, setChecked } from "./api";
import { Ask } from "./Ask";
import { called, toCheck } from "./words";

/** Those who have a number to compare. */
export const others = (people: Person[]) => people.filter((person) => !person.you);

/** Above the chat. Nothing while they are alone in the group. */
export function CheckButton({ people, open }: { people: Person[]; open: (id?: string) => void }) {
  const all = others(people);
  const left = all.filter((person) => !person.checked);
  if (!all.length) return null;
  return (
    <button
      className={left.length ? "toggle codes" : "toggle codes checked"}
      onClick={() => open(left.length === 1 ? left[0]!.id : undefined)}
    >
      {toCheck(left.length)}
    </button>
  );
}

export function CheckPopup({ person, done }: { person: Person; done: () => void }) {
  // What they compared, whatever happens meanwhile.
  const [{ id, number, checked }] = useState(person);
  const name = called(person);
  return (
    <Ask
      title={`Safety number with ${name}`}
      yes={checked ? "Mark as not checked" : "They match"}
      go={() => setChecked(id, number ?? "", !checked)}
      done={done}
    >
      <p>
        {checked
          ? `You have checked this. ${name} still sees the same digits.`
          : `Compare these digits with ${name}, in person or on a call where you know their voice. Not in this chat.`}
      </p>
      <p className="digits" dir="ltr">
        {(number ?? "").split(" ").map((group, i) => (
          <span key={i}>{group}</span>
        ))}
      </p>
      {!checked && (
        <ul className="facts">
          <li>They find the same digits in their own app, in the menu beside your name.</li>
          <li>If even one digit is different, do not click. Someone may be posing as {name}.</li>
          <li>Only you see that you checked. They have to check too.</li>
        </ul>
      )}
    </Ask>
  );
}

/** Everyone, to pick whose number to compare. */
export function CodesPopup({ people, pick, done }: {
  people: Person[];
  pick: (id: string) => void;
  done: () => void;
}) {
  const box = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  return (
    <dialog ref={box} className="card" aria-labelledby="codes" onClose={done}>
      <h1 id="codes">Safety numbers</h1>
      <p>Comparing one shows that nobody is posing as that friend.</p>
      <ul className="list">
        {others(people).map((person) => (
          <li key={person.id}>
            <span>
              <span className="name" dir="auto">
                {called(person)}
              </span>
              <span className="role">{person.checked ? "Checked" : "Not checked"}</span>
            </span>
            <button
              className="plain"
              aria-label={`${person.checked ? "Show" : "Check"} the number with ${called(person)}`}
              onClick={() => pick(person.id)}
            >
              {person.checked ? "Show" : "Check"}
            </button>
          </li>
        ))}
      </ul>
      <div className="row">
        <button className="main" autoFocus onClick={() => box.current?.close()}>
          Done
        </button>
      </div>
    </dialog>
  );
}
