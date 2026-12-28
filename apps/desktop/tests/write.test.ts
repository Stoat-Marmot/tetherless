import assert from "node:assert/strict";
import { test } from "node:test";
import { setImmediate as turn, setTimeout as sleep } from "node:timers/promises";
import { STATES } from "../src/words.ts";
import { type Draft, writer } from "../src/write.ts";

/** The app saves a message only when told to. */
function box(limit?: number) {
  const asked: { text: string; save: () => void; fail: () => void }[] = [];
  const now = { draft: { text: "", error: "" } as Draft, sent: 0 };
  const send = (text: string) =>
    new Promise<void>((save, fail) => asked.push({ text, save, fail: () => fail("the disk is full") }));
  const writing = writer(send, (draft) => (now.draft = draft), () => (now.sent += 1), limit);
  const write = (text: string) => {
    writing.type(text);
    void writing.submit();
  };
  return { asked, now, writing, write };
}

test("what is typed while a message is being saved stays", async () => {
  const { asked, now, writing, write } = box();
  write("first");
  writing.type("sec");
  asked[0]?.save();
  await turn();
  assert.deepEqual(now, { draft: { text: "sec", error: "" }, sent: 1 });
});

test("messages sent quickly go one at a time and in order", async () => {
  const { asked, now, write } = box();
  write("one");
  write("two");
  write(" ");
  assert.deepEqual(asked.map((a) => a.text), ["one"]);
  asked[0]?.save();
  await turn();
  assert.deepEqual(asked.map((a) => a.text), ["one", "two"]);
  asked[1]?.save();
  await turn();
  assert.equal(now.sent, 2);
  assert.equal(asked.length, 2, "spaces are not a message");
});

test("nothing is lost if a message cannot be saved", async () => {
  const { asked, now, writing, write } = box();
  write("one");
  write("two");
  writing.type("thr");
  asked[0]?.fail();
  await turn();
  assert.deepEqual(now.draft, { text: "one\ntwo\nthr", error: "Not sent: the disk is full." });
  void writing.submit();
  assert.equal(asked[1]?.text, "one\ntwo\nthr", "and it can be sent again");
  asked[1]?.save();
  await turn();
  assert.deepEqual(now.draft, { text: "", error: "" });
});

test("it says so if the app does not answer, and what may be lost", async () => {
  const { asked, now, write } = box(10);
  write("hello");
  await sleep(50);
  assert.match(now.draft.error, /not answering.*hello/);
  assert.equal(now.draft.text, "", "it may still be sent, so sending it twice is not offered");
  asked[0]?.save();
  await turn();
  assert.equal(now.draft.error, "");
});

test("nothing disappears behind a message that the app never answers", async () => {
  const { asked, now, writing, write } = box(10);
  write("one");
  write("two");
  writing.type("three");
  await sleep(50);
  assert.equal(now.draft.text, "two\nthree");
  void writing.submit();
  assert.equal(now.draft.text, "two\nthree", "it stays in the box");
  assert.match(now.draft.error, /not answering.*one/);
  // It answers after all.
  asked[0]?.save();
  await turn();
  assert.equal(now.draft.error, "");
  void writing.submit();
  assert.deepEqual(asked.map((a) => a.text), ["one", "two\nthree"]);
  assert.equal(now.draft.text, "");
});

test("it does not claim that nobody has a message", () => {
  assert.match(STATES.stopped, /^Nobody confirmed/);
});
