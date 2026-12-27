import assert from "node:assert/strict";
import { test } from "node:test";
import { setImmediate as turn } from "node:timers/promises";
import { oneAtATime } from "../src/refresh.ts";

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
