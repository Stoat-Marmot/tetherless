import assert from "node:assert/strict";
import { test } from "node:test";
import type { Chat, Line } from "../src/api.ts";
import { pager } from "../src/pages.ts";
import { times } from "../src/words.ts";

/** A chat with messages 1 to `last`, read the way the app does, two to a page. */
function saved(last: number) {
  const chat = { last, fail: false };
  const pages = pager(async (from, more) => {
    if (chat.fail) throw "the disk is full";
    const start = Math.max(1, (from ?? chat.last + 1) - (more || from === null ? 2 : 0));
    const numbers = Array.from({ length: chat.last - start + 1 }, (_, i) => start + i);
    return { lines: numbers.map((number) => ({ number }) as Line), older: start > 1, late: [] } satisfies Chat;
  });
  const get = async (following: boolean) => (await pages.get(following)).lines.map((line) => line.number);
  return { chat, pages, get };
}

test("only the last page is read while following new messages", async () => {
  const { chat, get } = saved(9);
  assert.deepEqual(await get(true), [8, 9]);
  chat.last = 10;
  assert.deepEqual(await get(true), [9, 10]);
});

test("what someone scrolled up to stays when new messages come", async () => {
  const { chat, pages, get } = saved(9);
  await get(true);
  pages.older();
  assert.deepEqual(await get(false), [6, 7, 8, 9]);
  chat.last = 10;
  assert.deepEqual(await get(false), [6, 7, 8, 9, 10], "one page, not one more each time");
  assert.deepEqual(await get(true), [9, 10], "back at the bottom");
});

test("a late message further up is loaded with what is around it", async () => {
  const { pages, get } = saved(9);
  await get(true);
  pages.show(4);
  assert.deepEqual(await get(false), [2, 3, 4, 5, 6, 7, 8, 9]);
  assert.deepEqual(await get(false), [2, 3, 4, 5, 6, 7, 8, 9]);
});

test("a failure does not forget what was asked for", async () => {
  const { chat, pages, get } = saved(9);
  await get(true);
  chat.fail = true;
  pages.older();
  await assert.rejects(get(false));
  chat.fail = false;
  assert.deepEqual(await get(false), [6, 7, 8, 9]);
});

test("a time that cannot be true is never shown as when it was written", () => {
  const [noon, day] = [new Date(2026, 0, 5, 12).getTime() / 1000, 24 * 60 * 60];
  const line = { sent: noon, arrived: noon + day, late: false, clocks_differ: false };
  const written = times(line);
  assert.ok(!written.includes("rrived"));
  const late = times({ ...line, late: true });
  assert.ok(late.startsWith(written) && late.includes("arrived late"));
  const wrong = times({ ...line, sent: noon + 9 * day, clocks_differ: true });
  assert.ok(wrong.startsWith("Arrived") && !wrong.includes("14"), wrong);
});
