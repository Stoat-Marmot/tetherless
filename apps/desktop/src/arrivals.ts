import type { Home } from "./api";

/**
 * Says what changed about who is in the group while the window was open. Give it each new `Home`, in
 * order. What was already so when the window opened is not news.
 */
export function arrivals() {
  let before: Home | undefined;
  return (home: Home): string[] => {
    const last = before;
    // Nothing is known while the profile is opening.
    if (home.group === "unknown") return [];
    before = home;
    if (!last || home.group !== "in") return [];
    if (last.group === "removed") {
      return ["You are back in the group. You will not see messages from while you were out."];
    }
    if (last.group === "none") {
      const alone = home.people.length === 1;
      return [
        alone
          ? "Your group is ready. Nobody else is in it yet."
          : "You are in the group. You can see messages from now on, not older ones.",
      ];
    }
    const were = new Set(last.people.map((person) => person.id));
    return home.people.filter((person) => !person.you && !were.has(person.id)).map(({ name, invited_by: by }) => {
      if (!by) return `${name} joined.`;
      return `${name} joined. ${by} invited them.`;
    });
  };
}
