import type { Line, Move, Person } from "./api";

/** What to call someone in a sentence, with their code if the name could be someone else's. */
export const called = ({ id, name, unclear }: Pick<Person, "id" | "name" | "unclear">) => (unclear ? `${name} (${id})` : name);

/** How far one of our own messages has got. We only know who confirmed it, not who has it. */
export const STATES = {
  waiting: "Waiting for a friend's app",
  reached: "Reached a friend's app",
  stopped: "Nobody confirmed this, and it is no longer being sent",
};

function when(seconds: number) {
  const date = new Date(seconds * 1000);
  const time = date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  const today = date.toDateString() === new Date().toDateString();
  return today ? time : `${date.toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" })}, ${time}`;
}

/** The day that something happens, like 7 January. */
export const day = (seconds: number) =>
  new Date(seconds * 1000).toLocaleDateString([], { day: "numeric", month: "long" });

/** The same with the time. */
export const dayAndTime = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString([], { day: "numeric", month: "long", hour: "numeric", minute: "2-digit" });

/** After being away for so long that nobody carried the messages any more. */
export const missedNotice = (since: number) => `Welcome back. Messages before ${day(since)} aren\u2019t available.`;

export const quietNotice = (name: string) =>
  `${name} hasn\u2019t been online for 3 months. Are they still part of the group?`;

/** When an invite stops working, which is never more than a day away. */
export function until(seconds: number) {
  const date = new Date(seconds * 1000);
  const day = new Date();
  const time = date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (date.toDateString() === day.toDateString()) return `${time} today`;
  day.setDate(day.getDate() + 1);
  return date.toDateString() === day.toDateString() ? `${time} tomorrow` : when(seconds);
}

export const cancelledNotice = (count: number, canInvite: boolean) =>
  `The group changed, so ${count === 1 ? "your unused invite was" : `your ${count} unused invites were`} cancelled. ` +
  (canInvite ? "Make a new one if you still need it." : "Only the owner and admins can make a new one.");

/** Someone who has their backup could be behind it, so friends should notice. */
export const movedNotice = (move: Move) =>
  `${move.name} moved to another PC on ${day(move.at)}. If they did not tell you about it, ask them, but not in Tetherless.`;

/** When a message was written, and when it came if that explains where it is. */
export function times(line: Pick<Line, "sent" | "arrived" | "late" | "clocks_differ">) {
  // A time that has not come yet cannot be true, so it is not shown.
  if (line.clocks_differ && line.late) {
    return `Arrived late: ${when(line.arrived)}. Its sender's clock says later than yours`;
  }
  if (line.clocks_differ) return `Arrived ${when(line.arrived)}, but its sender's clock says later than yours`;
  return line.late ? `${when(line.sent)}, arrived late: ${when(line.arrived)}` : when(line.sent);
}

/** How many people still have a safety number to compare, as the button above the chat says it. */
export const toCheck = (count: number) =>
  count === 0 ? "All codes checked" : count === 1 ? "1 code to check" : `${count} codes to check`;

/** After someone is out or no longer an admin. Whom they let in may be someone else than it seems. */
export function letIn(name: string, invited: string[], maybe: string[]) {
  const said = [
    invited.length > 0 && `${name} had invited ${invited.join(", ")}.`,
    maybe.length > 0 && `${name} may have let in ${maybe.join(", ")}, but the app cannot tell for certain.`,
  ].filter(Boolean);
  if (!said.length) return "";
  const who = invited.length + maybe.length === 1 ? "who that is" : "who each of them is";
  return `${said.join(" ")} Make sure that you know ${who}.`;
}

export const sending = (count: number) => (count === 1 ? "Sending a message…" : `Sending ${count} messages…`);

export const newBelow = (count: number) => (count === 1 ? "1 new message" : `${count} new messages`);

export const lateNotice = (count: number) =>
  count === 1
    ? "A message arrived late. It is further up, where it belongs."
    : `${count} messages arrived late. They are further up, where they belong, and each one is marked.`;
