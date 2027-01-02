import { changeMember, type Company, type Left, type MemberChange, type Person } from "./api";
import { Ask } from "./Ask";
import { Heard } from "./Heard";
import { Menu } from "./Menu";
import { Unclear } from "./Names";
import { called, letIn } from "./words";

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

export function Member({ person, ask, name, check }: {
  person: Person;
  ask: (change: MemberChange) => void;
  /** They want to give them a nickname. */
  name: () => void;
  /** They want to see the safety number. */
  check: () => void;
}) {
  const about = [person.role, person.leaving && "leaving", !person.you && !person.checked && "code not checked"].filter(Boolean).join(", ");
  const by = person.invited_by;
  return (
    <li data-person={person.id}>
      <Picture name={person.name} small />
      <div className="who">
        <div className="top">
          <span className="name" dir="auto" title={person.name}>
            {person.name}
          </span>
          {!person.you && (
            <Menu
              label={`Change ${called(person)}`}
              choices={[
                { key: "nickname" as const, words: person.nicknamed ? "Change nickname" : "Set nickname" },
                { key: "check" as const, words: person.checked ? "Show safety number" : "Check safety number" },
                ...person.can.map((key) => ({ key, words: MENU[key] })),
              ]}
              pick={(key) => (key === "nickname" ? name() : key === "check" ? check() : ask(key))}
            />
          )}
        </div>
        {person.unclear && <Unclear code={person.id} />}
        {(person.you || person.nicknamed) && person.chosen !== null && (
          <span className="role">
            {person.you ? "Friends see: " : "Calls themselves: "}
            <span dir="auto">{person.chosen}</span>
          </span>
        )}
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

/** Opens the menu of someone in the list, once the list is there and has stopped moving. */
export function openMenu(id: string) {
  const find = () => document.querySelector<HTMLElement>(`[data-person="${CSS.escape(id)}"] .more`);
  requestAnimationFrame(() => {
    find()?.scrollIntoView({ block: "nearest" });
    // Scrolling would close it.
    requestAnimationFrame(() => requestAnimationFrame(() => find()?.click()));
  });
}

/** They are only here to be given a nickname, which their messages then show. */
export function Former({ person, name }: { person: Left; name: () => void }) {
  return (
    <li>
      <Picture name={person.name} small />
      <div className="who">
        <div className="top">
          <span className="name" dir="auto" title={person.name}>
            {person.name}
          </span>
          <Menu
            label={`Change ${called(person)}`}
            choices={[{ key: "nickname" as const, words: person.nicknamed ? "Change nickname" : "Set nickname" }]}
            pick={name}
          />
        </div>
        {person.unclear && <Unclear code={person.id} />}
        {person.nicknamed && person.chosen !== null && (
          <span className="role">
            Called themselves: <span dir="auto">{person.chosen}</span>
          </span>
        )}
      </div>
    </li>
  );
}

function words(person: Person, change: MemberChange) {
  const name = called(person);
  const { undoes } = person;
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
export function MemberPopup({ person, change, company, only, say, done }: {
  person: Person;
  change: MemberChange;
  company: Company;
  /** Nobody else, apart from themselves, can change the group. */
  only: boolean;
  /** Something they should know once it worked. */
  say: (note: string) => void;
  done: () => void;
}) {
  const { title, facts, yes } = words(person, change);
  return (
    <Ask
      title={title}
      yes={yes}
      deletes={change === "remove"}
      ready={company !== "nobody"}
      go={async () => {
        await changeMember(person.id, change, person.undoes);
        const note = letIn(called(person), person.invited, person.maybe_invited);
        if (change !== "promote" && note) say(note);
      }}
      done={done}
    >
      <ul className="facts">
        {facts.map((fact) => (
          <li key={fact}>{fact}</li>
        ))}
      </ul>
      <Heard company={company} later={!only} />
    </Ask>
  );
}
