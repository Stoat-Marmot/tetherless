import assert from "node:assert/strict";
import { test } from "node:test";
import { setImmediate as turn } from "node:timers/promises";
import type { Line } from "../src/api.ts";
import { oneAtATime, refresher } from "../src/refresh.ts";

test("an older answer cannot replace a newer one", async () => {
  let saved = "old";
  let shown = "";
  const answers: (() => void)[] = [];
  const refresh = oneAtATime(async () => {
    const read = saved;
    await new Promise<void>((done) => answers.push(done));
    shown = read;
  });
  void refresh(true);
  saved = "new";
  void refresh(true);
  // Whichever is answered last must not be the older one.
  while (answers.length > 0) {
    answers.pop()?.();
    await turn();
  }
  assert.equal(shown, "new");
});

test("many requests at once become one more run, which reads everything if any asked to", async () => {
  const runs: boolean[] = [];
  const refresh = oneAtATime(async (everything) => {
    runs.push(everything);
    await turn();
  });
  await Promise.all([refresh(false), refresh(false), refresh(true), refresh(false)]);
  assert.deepEqual(runs, [false, true]);
  await refresh(false);
  assert.deepEqual(runs, [false, true, false]);
});

test("a run that fails does not stop later ones", async () => {
  let runs = 0;
  const refresh = oneAtATime(async () => {
    runs += 1;
    if (runs === 1) throw new Error("no");
  });
  await assert.rejects(refresh(true));
  await refresh(true);
  assert.equal(runs, 2);
});

const people = { problem: null, notices: [], can_write: true, on_relay: true, people: [] };
const line = { number: 1, author: "a", name: "A", you: false, sent: 0, text: "hello", state: null };

/** A window whose app does as it is told: answer, fail, or never answer. */
function watch(limit?: number) {
  const seen = { lines: 0, problem: "", reads: 0 };
  const does = { home: "answer", messages: "answer", lines: [line] as Line[] };
  const act = <T>(how: string, value: T) =>
    how === "answer" ? Promise.resolve(value) : how === "fail" ? Promise.reject("no") : new Promise<T>(() => {});
  const refresh = refresher(
    {
      getHome: () => act(does.home, people),
      getMessages: () => {
        seen.reads += 1;
        return act(does.messages, { lines: does.lines, older: false, newer: false, late: null });
      },
      showHome: () => {},
      showChat: (chat) => (seen.lines = chat.lines.length),
      showProblem: (text) => (seen.problem = text),
    },
    limit,
  );
  return { seen, does, refresh };
}

for (const part of ["home", "messages"] as const) {
  for (const how of ["fail", "never"]) {
    test(`a new message is shown after ${part} did this once: ${how}`, async () => {
      const { seen, does, refresh } = watch(20);
      does[part] = how;
      await refresh(true);
      assert.equal(seen.lines, 0);
      assert.match(seen.problem, /keeps trying/);
      does[part] = "answer";
      // Only the timer asks now, and it does not ask for everything.
      await refresh(false);
      assert.equal(seen.lines, 1);
      assert.equal(seen.problem, "");
      const { reads } = seen;
      await refresh(false);
      assert.equal(seen.reads, reads, "nothing left to read");
    });
  }
}

test("messages are read again for as long as one is waiting", async () => {
  const { seen, does, refresh } = watch();
  does.lines = [{ ...line, you: true, state: "waiting" }];
  await refresh(true);
  does.lines = [{ ...line, you: true, state: "reached" }];
  await refresh(false);
  await refresh(false);
  assert.equal(seen.reads, 2);
});
