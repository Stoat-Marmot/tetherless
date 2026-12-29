import assert from "node:assert/strict";
import { test } from "node:test";
import { setImmediate as turn, setTimeout as sleep } from "node:timers/promises";
import type { News } from "../src/api.ts";
import { reader, SEEN_AFTER, saver } from "../src/reader.ts";

/** Someone who has the window open, and has read up to message 9. */
function opened() {
  const clock = { now: 100 };
  const reading = reader(() => clock.now);
  reading.here(true);
  const line = (number: number) => ({ number, you: false, late: false });
  /** Everything from message 5 to `last` is loaded, and all after `read` is new. */
  function chat(last: number, read = 9, order?: number[]) {
    const numbers = order ?? Array.from({ length: last - 4 }, (_, i) => 5 + i);
    const fresh = numbers.filter((n) => n > read);
    const news: News | null = fresh.length ? { first: fresh[0]!, last, below: 0 } : null;
    return { lines: numbers.map(line), newer: false, read, news };
  }
  /** Reads the chat and puts it on the screen, as the window does. */
  function show(what: ReturnType<typeof chat>, following = true) {
    const first = reading.look(what, following);
    reading.shown(what);
    return first;
  }
  /** These are on the screen for so long. */
  function watch(numbers: number[], time = SEEN_AFTER) {
    reading.onScreen(numbers);
    clock.now += time;
    return reading.onScreen(numbers);
  }
  show(chat(9));
  return { clock, reading, chat, show, watch };
}

test("a message counts as read once it was on the screen for a while", () => {
  const { reading, chat, show, watch } = opened();
  assert.equal(show(chat(10)), 10);
  assert.equal(reading.line(), null, "it just follows");
  assert.equal(watch([10], SEEN_AFTER - 1), true, "look again later");
  assert.equal(reading.read(), 9);
  assert.equal(watch([10], 1), false);
  assert.equal(reading.read(), 10);
  assert.equal(reading.first(), null);
});

test("it has to stay on the screen all that time", () => {
  const { reading, chat, show, watch } = opened();
  show(chat(10));
  watch([10], SEEN_AFTER - 1);
  reading.onScreen([]);
  watch([10], SEEN_AFTER - 1);
  assert.equal(reading.read(), 9);
});

test("what they did not see is not read, whatever was seen after it", () => {
  const { reading, chat, show, watch } = opened();
  // "hi all" came first, and then what they missed, which belongs above it.
  show(chat(10));
  show(chat(30, 9, [9, ...Array.from({ length: 20 }, (_, i) => 11 + i), 10]));
  assert.equal(reading.first(), 11);
  watch([28, 29, 30, 10]);
  assert.equal(reading.read(), 10);
  assert.equal(reading.first(), 11);
  reading.stop(11);
  assert.equal(reading.line(), 11);
});

test("nothing is skipped if the first new message is not loaded", () => {
  const { reading, chat, show, watch } = opened();
  const far = { ...chat(300), lines: chat(300).lines.slice(-50) };
  assert.equal(show(far), 10);
  watch(far.lines.map((l) => l.number));
  assert.equal(reading.read(), 9);
  assert.equal(reading.first(), 10);
});

test("what they missed gets a line, also if it comes in parts", () => {
  const { reading, chat, show } = opened();
  reading.here(false);
  show(chat(12));
  assert.equal(reading.line(), 10);
  reading.here(true);
  assert.equal(show(chat(12)), 10);
  show(chat(40));
  assert.equal(reading.line(), 10);
});

test("nothing counts as read while they use another window", () => {
  const { reading, chat, show, watch } = opened();
  show(chat(10));
  watch([10], SEEN_AFTER - 1);
  reading.here(false);
  assert.equal(watch([10]), false);
  assert.equal(reading.first(), null, "so it goes on following");
  // Away and back at once: the two seconds start again.
  const quick = opened();
  quick.show(quick.chat(10));
  quick.watch([10], SEEN_AFTER - 1);
  quick.reading.here(false);
  quick.reading.here(true);
  quick.show(quick.chat(10));
  quick.clock.now += 1;
  quick.reading.onScreen([10]);
  assert.equal(quick.reading.read(), 9);
  reading.here(true);
  watch([10]);
  assert.equal(reading.read(), 9, "that is still from before they came back");
  reading.reachedEnd();
  assert.equal(reading.read(), 9);
  show(chat(10));
  reading.reachedEnd();
  assert.equal(reading.read(), 10);
});

test("the line stays while they read, and moves once there is something newer than it", () => {
  const { reading, chat, show } = opened();
  reading.here(false);
  reading.here(true);
  show(chat(20));
  show(chat(21), false);
  assert.equal(reading.line(), 10, "not read to the end yet");
  reading.reachedEnd();
  show(chat(22, 21), false);
  assert.equal(reading.line(), 22);
});

test("the line goes when they come back and nothing is new", () => {
  const { reading, chat, show } = opened();
  reading.here(false);
  reading.here(true);
  show(chat(20));
  reading.reachedEnd();
  reading.here(true);
  assert.equal(reading.line(), 10, "they never left");
  reading.here(false);
  assert.equal(reading.line(), 10);
  reading.here(true);
  show(chat(20, 20));
  assert.equal(reading.line(), null);
});

test("going to the end counts only once the end is on the screen", () => {
  for (const act of ["goToEnd", "sent"] as const) {
    const { reading, chat, show } = opened();
    show(chat(50), false);
    if (act === "sent") reading.sent(reading.last());
    else reading.goToEnd();
    assert.equal(reading.read(), 9, "nothing has loaded yet");
    show({ ...chat(50), newer: true }, false);
    assert.equal(reading.read(), 9, "this is not the end");
    // One more came meanwhile, and that one they have not seen.
    assert.equal(show(chat(51)), 51);
    assert.equal(reading.read(), 50);
  }
});

test("what came while a message was being sent is not read", () => {
  const { reading, chat, show } = opened();
  show(chat(12), false);
  const known = reading.last();
  reading.here(false);
  show(chat(50), false);
  reading.sent(known);
  show(chat(50));
  assert.equal(reading.read(), 12);
  assert.equal(reading.line(), 13);
  // Nothing was new to them when they pressed Enter.
  const other = opened();
  other.reading.sent(null);
  other.show(other.chat(50));
  assert.equal(other.reading.read(), 9);
});

test("a jump that they replaced with something else marks nothing as read", () => {
  const { reading, chat, show } = opened();
  show(chat(50), false);
  reading.goToEnd();
  reading.moved();
  show(chat(50), false);
  assert.equal(reading.read(), 9);
});

test("their own messages and late ones are not new", () => {
  const { reading, chat, show, watch } = opened();
  const now = chat(12);
  const line = { number: 10, you: false, late: false };
  assert.ok(reading.isNew(now, line));
  assert.ok(!reading.isNew(now, { ...line, you: true }));
  assert.ok(!reading.isNew(now, { ...line, late: true }));
  assert.ok(!reading.isNew(now, { ...line, number: 9 }));
  const below = { ...now, news: { ...now.news!, below: 3 } };
  assert.equal(reading.below(below), 3);
  // It could not be saved, so the app still calls them new.
  show(now);
  watch([10, 11, 12]);
  assert.ok(!reading.isNew(now, line));
  assert.equal(reading.below(below), 0);
});

test("what they read is saved again until that works", async () => {
  const [tried, told]: [number[], string[]] = [[], []];
  let broken = true;
  const saving = saver(
    async (last) => {
      tried.push(last);
      if (broken) throw "the disk is full";
    },
    (why) => told.push(why),
  );
  saving.want(5);
  await turn();
  saving.want(5);
  await turn();
  assert.deepEqual([tried, told], [[5], ["the disk is full"]]);
  broken = false;
  saving.retry();
  await turn();
  saving.want(4);
  saving.retry();
  await turn();
  assert.deepEqual([tried, told], [[5, 5], ["the disk is full", ""]]);
});

test("a save that is never answered is tried again too, and they are told", async () => {
  const [tried, told]: [number[], string[]] = [[], []];
  const saving = saver(
    (last) => {
      tried.push(last);
      return tried.length === 1 ? new Promise(() => {}) : Promise.resolve();
    },
    (why) => told.push(why),
    10,
  );
  saving.want(5);
  await sleep(50);
  assert.match(told[0] ?? "", /not answering/);
  saving.retry();
  await turn();
  assert.deepEqual([tried, told[1]], [[5, 5], ""]);
});
