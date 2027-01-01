import assert from "node:assert/strict";
import { test } from "node:test";
import { GROUPS, grouped, isFew, missing, naming, search, toned } from "../src/emoji.ts";

const groups = grouped(new Set());
const all = groups.flat();
const find = (typed: string) => search(all, typed).map(({ emoji }) => emoji);
const named = (name: string) => all.find((one) => one.name === name)!;

test("the list is whole", () => {
  assert.equal(groups.length, GROUPS.length);
  for (const [i, [, emoji]] of GROUPS.entries()) assert.ok(groups[i]!.some((one) => one.emoji === emoji), emoji);
  assert.ok(all.length > 1500);
  assert.equal(new Set(all.map(({ emoji }) => emoji)).size, all.length);
  for (const one of all) assert.ok(one.emoji && one.name && isFew(one.emoji), JSON.stringify(one));
  // Windows shows letters for the flags of countries, and a black flag for England.
  assert.ok(!all.some(({ emoji }) => /[\u{1F1E6}-\u{1F1FF}\u{E007F}]/u.test(emoji)));
});

test("an emoji is found by the start of its name or of a word about it", () => {
  assert.equal(find("piz")[0], "🍕");
  assert.equal(find("Thumbs_Up")[0], "👍");
  assert.equal(find("thumbs up")[0], "👍");
  assert.ok(find("lol").includes("😂"));
  assert.ok(!find("izza").includes("🍕"));
  assert.deepEqual(find(" "), []);
  assert.deepEqual(find("zzzz"), []);
  assert.equal(find("heart")[0], "❤️");
  assert.equal(find("hea")[0], "❤️");
  assert.equal(find("smile")[0], "😄");
  assert.equal(find("laugh")[0], "😂");
  // The name itself comes before longer ones.
  assert.equal(find("cat")[0], named("cat").emoji);
});

test("a colon starts a name only where nothing else is meant", () => {
  assert.deepEqual(naming("hi :piz", 7), { at: 3, typed: "piz" });
  assert.deepEqual(naming(":thumbs_up now", 10), { at: 0, typed: "thumbs_up" });
  for (const text of ["10:30", "at :30", ":)", ":D", ":p", "http://x", "note:this", ":pizza ", ":pizza:"]) {
    assert.equal(naming(text, text.length), null, text);
  }
});

test("everyone in an emoji gets the skin tone", () => {
  assert.equal(toned(named("thumbs up"), 0), "👍");
  assert.equal(toned(named("thumbs up"), 3), "👍🏽");
  assert.equal(toned(named("victory hand"), 1), "✌🏻");
  assert.equal(toned(named("people holding hands"), 5), "🧑🏿‍🤝‍🧑🏿");
  assert.equal(toned(named("handshake"), 5), "🤝🏿");
  assert.equal(toned(named("pizza"), 5), "🍕");
  // Its skin tones came years after it.
  assert.equal(toned(named("people with bunny ears"), 5), "👯");
  // Each is one that exists.
  for (const one of all) assert.ok(isFew(toned(one, 2)), one.name);
  assert.ok(all.filter(({ tones }) => tones).length > 300);
});

test("only a few emoji on their own are larger", () => {
  for (const text of ["🍕", "🍕 👍🏽\n❤️", " 🏳️‍🌈 ", "1️⃣"]) assert.ok(isFew(text), text);
  for (const text of ["", " ", "1", "123", "🍕!", "🍕🍕🍕🍕", "a 🍕", "©", "#"]) assert.ok(!isFew(text), text);
  // A long text from someone else takes no time.
  const start = performance.now();
  isFew("🍕".repeat(2000));
  isFew(`🍕${" ".repeat(8000)}x`);
  isFew(`🍕 🍕${" \n".repeat(4000)}x`);
  assert.ok(performance.now() - start < 1000);
});

test("what an older Windows cannot draw is left out", () => {
  assert.deepEqual(missing(all, () => true), new Set());
  // One that lacks whatever came with 16, and draws those of 15.1 as two beside each other.
  const lacks = new Set(all.filter(({ version }) => version === 16 || version === 15.1).map(({ emoji }) => emoji));
  const gone = missing(all, (emoji) => !lacks.has(emoji));
  assert.deepEqual([...gone].sort(), [15.1, 16]);
  const left = grouped(gone).flat();
  assert.equal(left.length, all.length - lacks.size);
  assert.ok(!left.some(({ emoji }) => lacks.has(emoji)));
});
