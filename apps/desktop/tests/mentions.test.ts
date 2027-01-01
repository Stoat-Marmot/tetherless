import assert from "node:assert/strict";
import { test } from "node:test";
import type { Person } from "../src/api.ts";
import { asking, labelOf, matching, moved, pieces, withCodes } from "../src/mentions.ts";

const person = (id: string, name: string, you = false) => ({ id, name, you }) as Person;

test("each mention in a text becomes a name", () => {
  const [ann, ben] = [
    { code: "@aaaa", name: "Ann", you: false },
    { code: "@bbbb", name: "@aaaa", you: true },
  ];
  assert.deepEqual(pieces("hi @aaaa", []), ["hi @aaaa"]);
  assert.deepEqual(pieces("@aaaa@bbbb, @@aaaa @cccc", [ann, ben]), [ann, ben, ", @", ann, " @cccc"]);
  assert.deepEqual(pieces("nobody", [ann]), ["nobody"]);
  assert.deepEqual(pieces("", [ann]), []);
});

test("an @ asks for people only where a word can start", () => {
  assert.deepEqual(asking("@", 1), { at: 0, typed: "" });
  assert.deepEqual(asking("hi @Be there", 6), { at: 3, typed: "Be" });
  assert.deepEqual(asking("(@é", 3), { at: 1, typed: "é" });
  for (const [text, caret] of [["a@b", 3], ["@Ben ", 5], ["hi", 2], ["@Ben", 0], ["@a@b", 4]] as const) {
    assert.equal(asking(text, caret), null, text);
  }
});

test("names that begin with what was typed come first, without yourself", () => {
  const people = [person("1", "You", true), person("2", "Young Ben"), person("3", "Ben"), person("4", "Ann")];
  const names = (typed: string) => matching(people, typed).map((one) => one.name);
  assert.deepEqual(names(""), ["Young Ben", "Ben", "Ann"]);
  assert.deepEqual(names("bE"), ["Ben", "Young Ben"]);
  assert.deepEqual(names("you"), ["Young Ben"]);
});

test("two people with one name are told apart", () => {
  const people = [person("aaaa", "Ben"), person("cccc", "ann"), person("dddd", "Ann")];
  assert.deepEqual(people.map((one) => labelOf(one, people)), ["@Ben", "@cccc", "@dddd"]);
});

test("a pick stays with its place in the text, and what was not picked is only text", () => {
  const ben = { at: 3, label: "@Ben", code: "@aaaa" };
  /** `|` is where they are once it has changed. */
  const sent = (before: string, now: string, picks = [ben]) => {
    const after = now.replace("|", "");
    return withCodes(after, moved(picks, before, after, now.indexOf("|")));
  };
  assert.equal(sent("hi @Ben", "hi @Benさん|"), "hi @aaaaさん");
  assert.equal(sent("hi @Ben", "hi @Ben and @Ben|"), "hi @aaaa and @Ben");
  assert.equal(sent("hi @Ben", "@Ben| hi @Ben"), "@Ben hi @aaaa");
  assert.equal(sent("hi @Ben", "hi @|@Ben"), "hi @@aaaa");
  assert.equal(sent("hi @Ben", "|@Ben"), "@aaaa");
  // No longer him.
  assert.equal(sent("hi @Ben", "hi @Be|"), "hi @Be");
  assert.equal(sent("hi @Ben", "hi @Be|en"), "hi @Been");
  assert.equal(sent("hi @Ben", "new|"), "new");
  const two = [ben, { at: 8, label: "@Ben", code: "@bbbb" }];
  assert.equal(sent("hi @Ben @Ben", "|@Ben", two), "@bbbb");
  assert.equal(sent("hi @Ben @Ben", "hi @Ben, @|@Ben", two), "hi @aaaa, @@bbbb");
});
