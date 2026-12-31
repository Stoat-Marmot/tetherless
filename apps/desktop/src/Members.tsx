import { changeMember, type MemberChange, type Person } from "./api";
import { Ask } from "./Ask";
import { Menu } from "./Menu";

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

export function Member({ person, ask }: { person: Person; ask: (change: MemberChange) => void }) {
  const about = [person.role, !person.you && !person.checked && "code not checked"].filter(Boolean).join(", ");
  const by = person.invited_by;
  return (
    <li>
      <Picture name={person.name} small />
      <div className="who">
        <div className="top">
          <span className="name">{person.name}</span>
          {person.can.length > 0 && (
            <Menu
              label={`Change ${person.name}`}
              choices={person.can.map((key) => ({ key, words: MENU[key] }))}
              pick={ask}
            />
          )}
        </div>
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

function words({ name, undoes }: Person, change: MemberChange) {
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
export function MemberPopup({ person, change, done }: { person: Person; change: MemberChange; done: () => void }) {
  const { title, facts, yes } = words(person, change);
  return (
    <Ask
      title={title}
      yes={yes}
      deletes={change === "remove"}
      go={() => changeMember(person.id, change, person.undoes)}
      done={done}
    >
      <ul className="facts">
        {facts.map((fact) => (
          <li key={fact}>{fact}</li>
        ))}
      </ul>
    </Ask>
  );
}
