import assert from "node:assert/strict";
import { test } from "node:test";
import type { Chat, Line } from "../src/api.ts";
import { atEnd, pager, stayed } from "../src/pages.ts";
import { times } from "../src/words.ts";

/** A chat with messages 1 to `last`, read the way the app does, two to a page. */
function saved(last: number) {
  const chat = { last, fail: false, top: null as number | null, reads: 0, meanwhile: () => {} };
  const pages = pager(
    async (around) => {
      chat.reads += 1;
      if (chat.fail) throw "the disk is full";
      const start = Math.max(1, (around ?? chat.last + 1) - 2);
      const end = around === null ? chat.last : Math.min(chat.last, around + 2);
      const lines = Array.from({ length: end - start + 1 }, (_, i) => ({ number: start + i })) as Line[];
      chat.meanwhile();
      return { lines, older: start > 1, newer: end < chat.last, late: null, read: 0, news: null } satisfies Chat;
    },
    () => chat.top,
  );
  /** Reads it and shows it, as the window does. */
  const get = async () => {
    const answer = await pages.get();
    pages.shown(answer);
    return answer.lines.map((line) => line.number);
  };
  return { chat, pages, get };
}

test("only the last page is read while following new messages", async () => {
  const { chat, get } = saved(9);
  assert.deepEqual(await get(), [8, 9]);
  chat.last = 10;
  assert.deepEqual(await get(), [9, 10]);
});

test("someone who scrolled up gets what is around them, and never the whole chat", async () => {
  const { chat, get } = saved(9);
  await get();
  chat.top = 8;
  assert.deepEqual(await get(), [6, 7, 8, 9]);
  chat.top = 6;
  assert.deepEqual(await get(), [4, 5, 6, 7, 8]);
  chat.last = 10;
  assert.deepEqual(await get(), [4, 5, 6, 7, 8], "new messages change nothing here");
  chat.top = null;
  assert.deepEqual(await get(), [9, 10], "back at the bottom");
});

test("a late message further up is loaded with what is around it", async () => {
  const { chat, pages, get } = saved(9);
  await get();
  chat.top = 9;
  pages.show(4);
  assert.deepEqual(await get(), [2, 3, 4, 5, 6]);
  chat.top = 4;
  assert.deepEqual(await get(), [2, 3, 4, 5, 6]);
  chat.top = 5;
  assert.deepEqual(await get(), [3, 4, 5, 6, 7], "asked for once");
});

test("a late message asked for during a load is not forgotten", async () => {
  const { chat, pages, get } = saved(9);
  chat.meanwhile = () => {
    chat.meanwhile = () => {};
    pages.show(4);
  };
  assert.deepEqual(await get(), [2, 3, 4, 5, 6]);
});

test("what they scrolled to during a load does not disappear", async () => {
  const { chat, get } = saved(9);
  chat.meanwhile = () => (chat.top = 5);
  assert.deepEqual(await get(), [3, 4, 5, 6, 7]);
  assert.equal(chat.reads, 2);
  // Someone who scrolled up as the last page was read must not be left with only that.
  chat.top = null;
  chat.meanwhile = () => (chat.top = 8);
  assert.deepEqual(await get(), [8, 9]);
});

test("someone who never stops scrolling still gets an answer", async () => {
  const { chat, get } = saved(90);
  chat.top = 80;
  chat.meanwhile = () => (chat.top = (chat.top ?? 0) - 9);
  assert.equal((await get()).length, 5);
  assert.ok(chat.reads < 10);
});

test("a failure does not forget what was asked for", async () => {
  const { chat, pages, get } = saved(9);
  await get();
  chat.fail = true;
  pages.show(4);
  await assert.rejects(get());
  chat.fail = false;
  assert.deepEqual(await get(), [2, 3, 4, 5, 6]);
});

test("an answer that came too late to be shown does not count", async () => {
  const { pages, get } = saved(9);
  await get();
  pages.show(4);
  await pages.get();
  assert.deepEqual(await get(), [2, 3, 4, 5, 6], "still asked for");
  assert.deepEqual(await get(), [8, 9], "and only once");
});

test("showing an older answer does not forget what was asked for since", async () => {
  const { pages, get } = saved(9);
  pages.show(4);
  const older = await pages.get();
  pages.show(6);
  pages.shown(older);
  assert.deepEqual(await get(), [4, 5, 6, 7, 8]);
});

test("whoever goes somewhere else is not taken to what they asked for before", async () => {
  const { pages, get } = saved(9);
  pages.show(4);
  pages.forget();
  assert.deepEqual(await get(), [8, 9]);
});

test("someone who has just scrolled up is not pulled back down", () => {
  const at = { scrollTop: 900, scrollHeight: 1000, clientHeight: 100 };
  assert.ok(stayed(at, 900));
  assert.ok(stayed({ ...at, scrollHeight: 5000 }, 900), "new messages came");
  assert.ok(stayed({ scrollTop: 700, scrollHeight: 1000, clientHeight: 300 }, 900), "the window grew");
  assert.ok(!stayed({ ...at, scrollTop: 800 }, 900));
});

test("whoever reached the end is still there when the last messages are added", () => {
  const at = { scrollTop: 900, scrollHeight: 1000, clientHeight: 100 };
  assert.ok(atEnd(at, false));
  assert.ok(!atEnd(at, true), "there is more to load");
  const added = { ...at, scrollHeight: 1081 };
  assert.ok(atEnd(added, false, true));
  assert.ok(!atEnd(added, true, true));
  assert.ok(!atEnd(added, false), "they had scrolled up");
  assert.ok(!atEnd({ ...at, scrollHeight: 1101 }, false, true), "some of it would be skipped");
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
  const both = times({ ...line, sent: noon + 9 * day, clocks_differ: true, late: true });
  assert.ok(/late/.test(both) && /clock/.test(both) && !both.includes("14"), both);
});
