import type { Mention, Person } from "./api";

/** The app sends who was meant and not what they are called here, which can be a private nickname. */
export const codeOf = (person: Pick<Person, "id">) => `@${person.id}`;

/** A text with each mention taken out of it, in order. */
export function pieces(text: string, mentions: Mention[]): (string | Mention)[] {
  if (!mentions.length) return [text];
  const known = new Map(mentions.map((mention) => [mention.code, mention]));
  // Every code is as long as the others.
  const found: (string | Mention)[] = [];
  const length = mentions[0]!.code.length;
  let from = 0;
  for (let at = text.indexOf("@"); at >= 0; at = text.indexOf("@", at + 1)) {
    const mention = known.get(text.slice(at, at + length));
    if (!mention) continue;
    if (at > from) found.push(text.slice(from, at));
    found.push(mention);
    from = at + length;
    at = from - 1;
  }
  if (from < text.length) found.push(text.slice(from));
  return found;
}

/** What they have typed after an @ just before `caret`, and where that is. Not in an address like a@b. */
export function asking(text: string, caret: number) {
  const found = /(?:^|[\s([{"'])@([^\s@]*)$/u.exec(text.slice(0, caret));
  return found && { at: caret - found[1]!.length - 1, typed: found[1]! };
}

/** Whom they can pick. Those whose name begins with what they typed come first. */
export function matching(people: Person[], typed: string) {
  const part = typed.toLocaleLowerCase();
  const starts = (person: Person) => person.name.toLocaleLowerCase().startsWith(part);
  const found = people.filter((one) => !one.you && one.name.toLocaleLowerCase().includes(part));
  return [...found.filter(starts), ...found.filter((one) => !starts(one))];
}

/** What to write in the box for someone. Two people can have the same name. */
export function labelOf(person: Person, people: Person[]) {
  const same = people.filter((one) => one.name.toLocaleLowerCase() === person.name.toLocaleLowerCase());
  return person.unclear || same.length > 1 ? codeOf(person) : `@${person.name}`;
}

/** Someone they chose, where the text has the label for them. Typing the same name is not a mention. */
export type Chosen = { at: number; label: string; code: string };

/** Where those are once the text has changed. `caret` is where the change ended. */
export function moved(picks: Chosen[], before: string, after: string, caret = after.length) {
  if (!picks.length) return picks;
  // What is behind the caret is the same as before.
  let end = after.length - caret;
  if (!before.endsWith(after.slice(caret))) {
    end = 0;
    while (end < Math.min(before.length, after.length) && before.at(-1 - end) === after.at(-1 - end)) end++;
  }
  let start = 0;
  while (start < Math.min(before.length, after.length) - end && before[start] === after[start]) start++;
  const by = after.length - before.length;
  return picks.flatMap((pick) => {
    if (pick.at + pick.label.length <= start) return [pick];
    // They changed part of the label, so it is no longer that person.
    return pick.at >= before.length - end ? [{ ...pick, at: pick.at + by }] : [];
  });
}

/** The text with codes where they picked people. */
export function withCodes(text: string, picks: Chosen[] = []) {
  for (const { at, label, code } of [...picks].sort((a, b) => b.at - a.at)) {
    text = text.slice(0, at) + code + text.slice(at + label.length);
  }
  return text;
}
