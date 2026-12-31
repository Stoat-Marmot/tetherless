import type { Home } from "./api";

export const BACK = "You are back in the group. You will not see messages from while you were out.";
const JOINED = "You are in the group. You can see messages from now on, not older ones.";
/** They used an invite, but their own app never heard that they were out. */
export const ALREADY_IN = "Your friend's app says that you are in the group.";

const deletedNote = (name: string) => `# ${name} was deleted.`;
export const wasDeleted = (name: string, draft: boolean) =>
  deletedNote(name) + (draft ? " What you were writing there comes back if the channel does." : "");

/** Whether an earlier note is no longer worth saying, now that there are these. */
export const isOver = (note: string, more: string[], home: Home) =>
  (more.includes(BACK) && [ALREADY_IN, JOINED, BACK].includes(note)) ||
  home.channels.some(({ name }) => note.startsWith(deletedNote(name)));

/**
 * Says what changed about who is in the group while the window was open. Give it each new `Home`, in
 * order. What was already so when the window opened is not news.
 */
export function arrivals() {
  let before: Home | undefined;
  /** Everyone who was in the group since the window opened. */
  const known = new Set<string>();
  return (home: Home): string[] => {
    const last = before;
    // Nothing is known while the profile is opening.
    if (home.group === "unknown") return [];
    before = home;
    const [were, wasHere] = [new Set(last?.people.map((person) => person.id)), new Set(known)];
    for (const person of home.people) known.add(person.id);
    if (!last || home.group !== "in") return [];
    if (last.group === "removed") {
      return [BACK];
    }
    if (last.group === "none") {
      const alone = home.people.length === 1;
      return [
        alone
          ? "Your group is ready. Nobody else is in it yet."
          : JOINED,
      ];
    }
    // Someone who was left out by a split for a moment did not join again. Nobody invited them.
    const joined = home.people.filter(({ id, you, invited_by: by }) => !you && !were.has(id) && (by || !wasHere.has(id)));
    return joined.map(({ name, invited_by: by }) => {
      if (!by) return `${name} joined.`;
      return `${name} joined. ${by} invited them.`;
    });
  };
}
