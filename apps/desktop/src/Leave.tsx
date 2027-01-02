import { useState } from "react";
import { deleteGroup, deleteKeptChat, type Home, leaveGroup } from "./api";
import { Ask } from "./Ask";

const roleOf = (home: Home) => home.people.find((person) => person.you)?.role ?? null;

/** They are the owner, and can delete the group instead of leaving it. */
const canDelete = (home: Home) => home.is_alone || home.may_start_over;

/** At the end of the settings. */
export function LeaveSetting({ home, leave }: { home: Home; leave: () => void }) {
  const [asked, setAsked] = useState(false);
  const owner = roleOf(home) === "owner";
  return (
    <fieldset>
      <legend>{canDelete(home) ? "Delete the group" : "Leave the group"}</legend>
      <div className="line">
        <p>
          {home.is_stuck
            ? "This PC can never use it again. Delete it to make a new one."
            : home.may_start_over
            ? "An admin's app can still repair it for this PC. Delete it only if no admin will ever be online again."
            : home.is_alone
            ? "Nobody else is in it. If you made it by mistake, you can delete it."
            : "You stop getting its messages, and your friends see that you left."}
        </p>
        <div className="row">
          <button className="plain" onClick={() => (owner && !canDelete(home) ? setAsked(true) : leave())}>
            {canDelete(home) ? "Delete group" : "Leave group"}
          </button>
        </div>
      </div>
      <p className="soft" role="status">
        {asked &&
          owner &&
          !canDelete(home) &&
          "You own this group, so you cannot leave it yet. Without an owner, nobody could choose the admins. A later version will let you hand the group over first."}
      </p>
    </fieldset>
  );
}

/** Whether they can do now what that button offers. */
export const canLeave = (home: Home) => home.group === "in" && (canDelete(home) || roleOf(home) !== "owner");

/** Nothing happens before they say yes here. */
export function LeavePopup({ home, done }: { home: Home; done: () => void }) {
  const [keep, setKeep] = useState(true);
  // It stays what they were asked, also if someone joins at that moment.
  const [deletes] = useState(canDelete(home));
  const [others] = useState(home.people.length > 1);
  const [waits] = useState(home.may_start_over && !home.is_stuck);
  if (deletes) {
    return (
      <Ask title="Delete this group?" yes="Delete group" deletes go={deleteGroup} done={done}>
        <ul className="facts">
          {waits && <li>If an admin comes online, their app repairs the group for this PC, and you lose nothing.</li>}
          <li>Its channels, its messages and your unused invites are deleted from this PC.</li>
          <li>This cannot be undone.</li>
          <li>After this, you can make or join another group.</li>
          {others && (
            <li>Your friends keep the old group. Each of them has to leave it and delete its messages before they can join your new one.</li>
          )}
        </ul>
      </Ask>
    );
  }
  return (
    <Ask title="Leave this group?" yes="Leave group" deletes go={() => leaveGroup(keep)} done={done}>
      <ul className="facts">
        <li>You stop getting messages from it at once, and can no longer send any.</li>
        <li>
          Your friends see that you are leaving, until {roleOf(home) === "admin" ? "the owner's app" : "an admin's app"} takes you
          off the member list.
        </li>
        <li>You can only come back with a new invite.</li>
      </ul>
      <fieldset>
        <legend>The messages on this PC</legend>
        <label>
          <input type="radio" name="keep" checked={keep} onChange={() => setKeep(true)} />
          <span>
            Keep them, to read only
            <span className="role">Until you delete them, or make or join another group.</span>
          </span>
        </label>
        <label>
          <input type="radio" name="keep" checked={!keep} onChange={() => setKeep(false)} />
          <span>
            Delete them now
            <span className="role">This cannot be undone.</span>
          </span>
        </label>
      </fieldset>
    </Ask>
  );
}

export function DeleteKept({ done }: { done: () => void }) {
  return (
    <Ask title="Delete this chat?" yes="Delete chat" deletes go={deleteKeptChat} done={done}>
      <p>The messages that you kept when you left the group are deleted from this PC. This cannot be undone.</p>
    </Ask>
  );
}
