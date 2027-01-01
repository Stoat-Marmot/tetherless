// Makes src/emojiList.ts again, which is only needed for a new version of Unicode:
//   npm pack emojibase-data, unpack it, and then: node tools/emoji-list.mjs <that folder>
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { toned } from "../src/emoji.ts";

const from = process.argv[2];
const read = (name) => JSON.parse(readFileSync(join(from, name), "utf8"));
const { version } = read("package.json");
const notice = readFileSync(join(from, "LICENSE"), "utf8").trim();
const all = read("en/data.json");
/** Windows 11 draws those of this version. */
const NEWEST = 17;
/** Some got their skin tones years later. An older Windows would draw a coloured square beside them. */
const NEWEST_TONES = 14;

const words = (text) => text.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
const wanted = all.filter(
  ({ group, version, emoji }) =>
    // 2 is for the skin tones by themselves. Windows has no pictures for the flags of countries and regions.
    group !== undefined && group !== 2 && version <= NEWEST && !/[\u{1F1E6}-\u{1F1FF}\u{E0061}]|\u{E007F}/u.test(emoji),
);
const groups = new Map();
for (const { group, order, emoji, label, tags = [], skins, version } of wanted.sort((a, b) => a.order - b.order)) {
  const light = skins?.find((skin) => skin.tone === 1);
  const tones = light?.emoji === toned({ emoji, tones: true }, 1) && light.version <= Math.max(NEWEST_TONES, version);
  if (skins && !tones) console.warn(`No skin tones for ${emoji} ${label}`);
  const known = new Set(words(label));
  const more = [...new Set(tags.flatMap(words))].filter((word) => !known.has(word));
  const line = [emoji, label, more.join(" "), tones ? "t" : "", version > 5 ? version : ""].join("|").replace(/\|+$/, "");
  groups.set(group, [...(groups.get(group) ?? []), line]);
}
const text = [...groups.values()].map((lines) => lines.join("\n")).join("\n\n");
if (/[`\\$]/.test(text)) throw new Error("This needs escaping");
writeFileSync(
  join(import.meta.dirname, "../src/emojiList.ts"),
  `// Made by tools/emoji-list.mjs from emojibase-data ${version}. Do not change it by hand.
//
${notice.split("\n").map((line) => `// ${line}`.trimEnd()).join("\n")}

/** One emoji on each line, with an empty line between groups: the emoji, its name, more words to find it
 * by, "t" if it comes in skin tones, and the version of Unicode it came with if that is after 5. */
export const LIST = \`
${text}
\`;
`,
);
console.log(`${wanted.length} emoji in ${groups.size} groups`);
