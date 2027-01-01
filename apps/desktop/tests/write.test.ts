import assert from "node:assert/strict";
import { test } from "node:test";
import { setImmediate as turn, setTimeout as sleep } from "node:timers/promises";
import { STATES } from "../src/words.ts";
import { type Draft, isUnsent, writer } from "../src/write.ts";

/** The app saves a message only when told to. */
function box(limit?: number) {
  const asked: { text: string; answers: number | null; save: () => void; fail: () => void }[] = [];
  const now = { draft: { text: "", error: "", waiting: 0 } as Draft, sent: 0 };
  const known: (number | null)[] = [];
  const send = (text: string, answers: number | null) =>
    new Promise<void>((save, fail) => asked.push({ text, answers, save, fail: () => fail("the disk is full") }));
  const writing = writer(send, (draft) => (now.draft = draft), (at) => {
    now.sent += 1;
    known.push(at);
  }, limit);
  const write = (text: string) => {
    writing.type(text);
    void writing.submit();
  };
  return { asked, now, known, writing, write };
}

test("what is typed while a message is being saved stays", async () => {
  const { asked, now, writing, write } = box();
  write("first");
  writing.type("sec");
  asked[0]?.save();
  await turn();
  assert.deepEqual(now, { draft: { text: "sec", error: "", waiting: 0 }, sent: 1 });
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

test("each message says what there was when Enter was pressed", async () => {
  const { asked, known, writing } = box();
  writing.type("one");
  void writing.submit(5);
  writing.type("two");
  void writing.submit(8);
  for (const _ of [1, 2]) {
    asked.at(-1)?.save();
    await turn();
  }
  assert.deepEqual(known, [5, 8]);
});

test("nothing is lost if a message cannot be saved", async () => {
  const { asked, now, writing, write } = box();
  write("one");
  write("two");
  writing.type("thr");
  asked[0]?.fail();
  await turn();
  assert.deepEqual(now.draft, { text: "one\ntwo\nthr", error: "Not sent: the disk is full.", waiting: 0 });
  void writing.submit();
  assert.equal(asked[1]?.text, "one\ntwo\nthr", "and it can be sent again");
  asked[1]?.save();
  await turn();
  assert.deepEqual(now.draft, { text: "", error: "", waiting: 0 });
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

test("it knows whether closing would lose a message", async () => {
  const { asked, now, writing, write } = box();
  writing.type("only typed");
  assert.ok(!isUnsent(now.draft));
  write("one");
  write("two");
  assert.equal(now.draft.waiting, 2);
  asked[0]?.save();
  await turn();
  assert.ok(isUnsent(now.draft), "two is still waiting");
  asked[1]?.fail();
  await turn();
  assert.ok(isUnsent(now.draft), "it is back in the box");
  writing.type("");
  assert.ok(!isUnsent(now.draft), "they gave up on it");
});

test("it does not claim that nobody has a message", () => {
  assert.match(STATES.stopped, /^Nobody confirmed/);
});

test("an answer is sent once, and comes back with what could not be sent", async () => {
  const { asked, now, writing, write } = box();
  const to = { number: 7, name: "Sam", text: "on?" };
  writing.answer(to);
  write("yes");
  assert.equal(now.draft.answers, undefined, "the next one is not an answer");
  write("no");
  asked[0]?.save();
  await turn();
  assert.deepEqual(asked.map((a) => a.answers), [7, null]);
  asked[1]?.fail();
  await turn();
  assert.equal(now.draft.answers, undefined);

  writing.type("");
  writing.answer(to);
  write("again");
  asked[2]?.fail();
  await turn();
  assert.deepEqual([now.draft.text, now.draft.answers], ["again", to]);
  // It belongs to the channel it was written in.
  assert.equal(writing.take()?.answers, undefined);
  assert.equal(now.draft.answers, undefined);
  assert.equal(writing.take(), undefined);
});

test("what comes back as one text answers nothing that only a part of it did", async () => {
  const { asked, now, writing, write } = box();
  write("for all");
  writing.answer({ number: 7, name: "Sam", text: "on?" });
  writing.type("yes");
  asked[0]?.fail();
  await turn();
  assert.deepEqual([now.draft.text, now.draft.answers], ["for all\nyes", undefined]);
});

test("whom they picked stays with the text, until it is sent", async () => {
  const { asked, now, writing } = box();
  const ben = { at: 0, label: "@Ben", code: "@aaaa" };
  for (let i = 0; i < 2; i++) {
    writing.type("@Ben ", 5, ben);
    void writing.submit();
  }
  writing.type("and @Ben", 8, { ...ben, at: 4, code: "@bbbb" });
  asked[0]?.fail();
  await turn();
  assert.equal(now.draft.text, "@Ben \n@Ben \nand @Ben");
  void writing.submit();
  assert.deepEqual(asked.map((a) => a.text), ["@aaaa ", "@aaaa \n@aaaa \nand @bbbb"]);
  asked[1]?.save();
  await turn();
  // Typed by hand, it is only text.
  writing.type("@Ben", 4);
  void writing.submit();
  assert.equal(asked[2]?.text, "@Ben");
});
