import assert from "node:assert/strict";
import { test } from "node:test";
import type { News } from "../src/api.ts";
import { reader } from "../src/reader.ts";

/** Someone who opened the window at 100 seconds. */
function opened() {
  const clock = { now: 100 };
  const reading = reader(() => clock.now);
  reading.here(true);
  /** Messages `first` to `last` are new, and the first was written and came at these times. */
  const chat = (first: number, last: number, sent = clock.now, arrived = clock.now) => ({
    newer: false,
    read: first - 1,
    news: { first, last, sent, arrived, below: 0 } satisfies News,
  });
  /** Looks and puts it on the screen, as the window does. */
  const look = (...what: Parameters<typeof reading.look>) => {
    const go = reading.look(...what);
    reading.shown();
    return go;
  };
  return { clock, reading, chat, look };
}

const nothing = { newer: false, read: 9, news: null };

test("whoever is at the end just follows", () => {
  const { reading, chat, look } = opened();
  assert.equal(look(nothing, true), false);
  assert.equal(look(chat(10, 10), true), false);
  assert.equal(reading.line(), null);
  assert.equal(reading.atEnd({ ...chat(10, 10), newer: true }), null, "there is more to load");
  assert.equal(reading.atEnd(chat(10, 10)), 10);
  assert.equal(reading.atEnd(chat(10, 10)), null, "saved once");
});

test("what they missed gets a line, also if it comes in parts after opening", () => {
  const { reading, chat, look } = opened();
  assert.equal(look(chat(10, 12, 50), true), true);
  assert.equal(reading.line(), 10);
  // All of it fits on the screen, so they have read it, and then the rest comes.
  assert.equal(reading.atEnd(chat(10, 12, 50)), 12);
  assert.equal(look(chat(13, 40, 60), true), true);
  assert.equal(reading.line(), 10, "still the first");
  // They are at the line now, and not at the end.
  assert.equal(look(chat(13, 60, 60), false), false);
  assert.equal(reading.line(), 10);
});

test("what came before they opened it was missed, even from a clock that is ahead", () => {
  const { reading, chat, look } = opened();
  assert.equal(look(chat(10, 12, 900, 50), true), true);
});

test("once they go to the end, the chat follows again", () => {
  for (const act of ["moved", "sent"] as const) {
    const { reading, chat, look } = opened();
    look(chat(10, 200, 50), true);
    reading[act]();
    assert.equal(reading.line(), act === "sent" ? null : 10);
    reading.atEnd(chat(10, 200, 50));
    assert.equal(look(chat(201, 202, 60), true), false);
    assert.equal(reading.line(), act === "sent" ? null : 10);
  }
});

test("the line stays while they read, and moves once there is something newer than it", () => {
  const { reading, chat, look } = opened();
  look(chat(10, 20, 50), true);
  reading.moved();
  look(chat(10, 21), false);
  assert.equal(reading.line(), 10, "not read to the end yet");
  reading.atEnd(chat(10, 21));
  reading.moved();
  assert.equal(look(chat(22, 22), false), false, "their place is kept");
  assert.equal(reading.line(), 22);
});

test("nothing counts as read while they use another window", () => {
  const { clock, reading, chat, look } = opened();
  look(nothing, true);
  reading.here(false);
  clock.now = 200;
  assert.equal(look(chat(10, 10), true), false, "it still follows");
  assert.equal(reading.line(), 10);
  assert.equal(reading.atEnd(chat(10, 10)), null);
  clock.now = 300;
  reading.here(true);
  assert.equal(look(chat(10, 60, 200, 200), true), true, "back to where they were");
  assert.equal(reading.line(), 10);
});

test("what was on the screen before they came back is not read by that", () => {
  const { reading, chat } = opened();
  reading.here(false);
  reading.look(chat(10, 200), true);
  reading.shown();
  reading.here(true);
  assert.equal(reading.atEnd(chat(10, 200)), null, "it has not gone to the line yet");
  assert.ok(reading.look(chat(10, 200, 50), true));
  assert.equal(reading.atEnd(chat(10, 200)), null, "the line still has to be loaded");
  reading.shown();
  assert.equal(reading.atEnd(chat(10, 200)), 200);
  // The rest comes, and what is on the screen is the end of what came before.
  assert.ok(reading.look(chat(201, 400, 50), true));
  assert.equal(reading.atEnd(chat(201, 400, 50)), null);
});

test("the line goes when they come back and nothing is new", () => {
  const { reading, chat, look } = opened();
  look(chat(10, 20, 50), true);
  reading.atEnd(chat(10, 20, 50));
  reading.here(true);
  assert.equal(reading.line(), 10, "they never left");
  reading.here(false);
  assert.equal(reading.line(), 10);
  reading.here(true);
  assert.equal(look({ newer: false, read: 20, news: null }, true), false);
  assert.equal(reading.line(), null);
});

test("their own messages and late ones are not new", () => {
  const { reading, chat, look } = opened();
  const now = { ...chat(10, 20), news: { ...chat(10, 20).news, below: 3 } };
  const line = { number: 10, you: false, late: false };
  assert.ok(reading.isNew(now, line));
  assert.ok(!reading.isNew(now, { ...line, you: true }));
  assert.ok(!reading.isNew(now, { ...line, late: true }));
  assert.ok(!reading.isNew(now, { ...line, number: 9 }));
  assert.equal(reading.below(now), 3);
  // It could not be saved, so the app still calls them new.
  reading.shown();
  reading.atEnd(now);
  assert.ok(!reading.isNew(now, line));
  assert.equal(reading.below(now), 0);
});
