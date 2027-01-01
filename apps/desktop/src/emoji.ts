// Finding emoji, and what this PC can draw. An emoji is sent as ordinary text.
import { LIST } from "./emojiList.ts";

export type Emoji = { emoji: string; name: string; words: string[]; tones: boolean; version: number };

/** What each group in the list is called, and which emoji stands for it. */
export const GROUPS = [
  ["Smileys", "😀"],
  ["People", "👋"],
  ["Animals and nature", "🐻"],
  ["Food and drink", "🍔"],
  ["Travel and places", "🚗"],
  ["Activities", "⚽"],
  ["Objects", "💡"],
  ["Symbols", "🔣"],
  ["Flags", "🏁"],
] as const;

export const TONES = ["No skin tone", "Light", "Medium-light", "Medium", "Medium-dark", "Dark"];

const wordsOf = (text: string) => text.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);

function read(line: string): Emoji {
  const [emoji = "", name = "", more = "", tones = "", version = "0"] = line.split("|");
  return { emoji, name, words: more.split(" ").filter(Boolean), tones: tones === "t", version: Number(version) };
}

/** Every emoji, by group, without those that came with these versions of Unicode. */
export const grouped = (missing: Set<number>) =>
  LIST.trim()
    .split("\n\n")
    .map((group) => group.split("\n").map(read).filter(({ version }) => !missing.has(version)));

/** What people mean by words that are in the names of many. */
const USUAL = { heart: "❤️", smile: "😄", laugh: "😂" };

/** The best ones first. What they typed can be the start of each word. */
export function search(all: Emoji[], typed: string) {
  const asked = wordsOf(typed);
  if (!asked.length) return [];
  const text = asked.join(" ");
  const usual = text.length > 2 && Object.entries(USUAL).find(([word]) => word.startsWith(text))?.[1];
  const rank = ({ emoji, name, words }: Emoji) => {
    if (emoji === usual) return 0;
    const own = wordsOf(name);
    const inName = asked.every((word) => own.some((one) => one.startsWith(word)));
    if (own.join(" ") === text) return 0;
    if (inName && own.join(" ").startsWith(text)) return 1;
    if (inName) return 2;
    return asked.every((word) => [...own, ...words].some((one) => one.startsWith(word))) ? 3 : 4;
  };
  return all
    .map((emoji) => ({ emoji, rank: rank(emoji) }))
    .filter(({ rank }) => rank < 4)
    .sort((a, b) => a.rank - b.rank)
    .map(({ emoji }) => emoji);
}

/** `tone` is a place in `TONES`. In an emoji of several people, each of them gets it. */
export function toned({ emoji, tones }: Pick<Emoji, "emoji" | "tones">, tone: number) {
  if (!tones || !tone) return emoji;
  const colour = String.fromCodePoint(0x1f3fa + tone);
  // Of two people holding hands, the hands between them have no colour of their own.
  return emoji.replace(
    /(?<!\u200d)🤝|(?!🤝)\p{Emoji_Modifier_Base}\uFE0F?/gu,
    (one) => one.replace("\uFE0F", "") + colour,
  );
}

/** What they have typed after a colon just before `caret`, and where that is. Not in 10:30 or :) */
export function naming(text: string, caret: number) {
  const found = /(?:^|\s):(\p{L}[\p{L}\p{N}_-]+)$/u.exec(text.slice(0, caret));
  return found && { at: caret - found[1]!.length - 1, typed: found[1]! };
}

// Made like this, since TypeScript knows this kind only for newer targets.
const FEW = new RegExp(String.raw`^\s*(?:\p{RGI_Emoji}\s*){1,3}$`, "v");

/** Whether a text is one to three emoji and nothing else, so it can be larger. */
export const isFew = (text: string) => FEW.test(text);

/** The versions of Unicode with emoji that cannot be drawn here. An older Windows lacks the newest ones. */
export function missing(all: Emoji[], draws: (emoji: string) => boolean) {
  // Those of one version come together, but ones made of several characters can be missing on their own.
  const samples = new Map<string, Emoji>();
  for (const one of all.filter(({ version }) => version)) {
    const kind = `${one.version} ${one.emoji.includes("\u200d")}`;
    if (!samples.has(kind)) samples.set(kind, one);
  }
  return new Set([...samples.values()].filter(({ emoji }) => !draws(emoji)).map(({ version }) => version));
}

/** Tries it in a picture that nobody sees. */
function drawer() {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 24;
  const at = canvas.getContext("2d", { willReadFrequently: true });
  if (!at) return () => true;
  at.font = '16px "Segoe UI Emoji", sans-serif';
  at.textBaseline = "top";
  const usual = at.measureText("😀").width;
  const draw = (emoji: string, colour: string) => {
    at.clearRect(0, 0, 24, 24);
    at.fillStyle = colour;
    at.fillText(emoji, 0, 2);
    return at.getImageData(0, 0, 24, 24).data;
  };
  return (emoji: string) => {
    // If it does not know how they belong together, it draws them beside each other.
    if (at.measureText(emoji).width > usual * 1.5) return false;
    // An emoji has its own colours. The box for what is missing has the one we ask for.
    const [black, white] = [draw(emoji, "#000"), draw(emoji, "#fff")];
    return black.some(Boolean) && black.every((part, i) => part === white[i]);
  };
}

let known: Emoji[][] | undefined;

/** Every emoji that this PC can draw, by group. Only worked out once. */
export function drawable() {
  known ??= grouped(missing(grouped(new Set()).flat(), drawer()));
  return known;
}
