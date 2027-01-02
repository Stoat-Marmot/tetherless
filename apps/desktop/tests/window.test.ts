// Runs the real page in a browser, with made-up messages. The other tests here only try its parts.
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { type Page, type Setup, start } from "./window/browser.ts";

/** Longer than a message has to be on the screen to count as seen. */
const SEEN = 2800;
const NEW = `document.querySelector("li.new")`;
const JUMP = `document.querySelector(".jump")`;
const SHOW = `document.querySelector(".notice.late button")`;
/** Which message is just below the line. */
const LINE = `Number(${NEW}?.nextElementSibling.dataset.number ?? 0)`;
const LIST = `document.querySelector("ol[aria-label=Messages]")`;
const AT_END = `${LIST}.scrollHeight - ${LIST}.scrollTop - ${LIST}.clientHeight < 2`;
const on = (number: number) => `(() => {
  const line = document.querySelector('li[data-number="${number}"]')?.getBoundingClientRect();
  const list = ${LIST}.getBoundingClientRect();
  return Boolean(line && line.top >= list.top - 1 && line.bottom <= list.bottom + 1);
})()`;
const notice = (text: string) => `document.querySelector(".chat").innerText.includes(${JSON.stringify(text)})`;

let browser: Awaited<ReturnType<typeof start>>;
before(async () => (browser = await start()));
after(() => browser?.stop());

function page(name: string, setup: Setup, work: (page: Page) => Promise<void>) {
  test(name, { timeout: 60_000 }, async () => {
    const page = await browser.open(setup);
    await work(page);
    await page.close();
  });
}

test("a browser that does not start leaves nothing running", { timeout: 60_000 }, async () => {
  const servers = () => process.getActiveResourcesInfo().filter((name) => name === "TCPServerWrap").length;
  const before = servers();
  // Node is a program too, but not a browser.
  await assert.rejects(start(process.execPath), /The browser stopped/);
  await sleep(100);
  assert.equal(servers(), before);
});

// Otherwise the run would say nothing until its time limit.
test("a browser that crashes ends the tests at once", { timeout: 60_000 }, async () => {
  const other = await start();
  try {
    await other.crash();
    const began = performance.now();
    await assert.rejects(other.open(), /The browser stopped/);
    await other.stop();
    assert.ok(performance.now() - began < 4000, "it does not wait for a browser that is gone");
  } finally {
    await other.stop();
  }
});

describe("the window", { concurrency: 4 }, () => {
  page("someone who missed messages starts at the first, and only the end counts as read", { read: 270 }, async (p) => {
    await p.until(`${LINE} === 271`);
    assert.ok(await p.get(on(271)));
    const [below, count] = await p.get(`[[...document.querySelectorAll("li[data-number]")].filter((l) =>
      l.getBoundingClientRect().bottom > ${LIST}.getBoundingClientRect().bottom + 1).length, parseInt(${JUMP}.innerText)]`);
    assert.equal(count, below);
    await sleep(SEEN);
    assert.deepEqual(await p.get("app.saved"), []);
    for (let i = 0; i < 20 && !(await p.get(AT_END)); i++) await p.wheel(500);
    await p.until("app.read === 300");
    assert.equal(await p.get(JUMP), null);
    assert.equal(await p.get(LINE), 271, "the line stays while they are here");
  });

  page("the first missed message can be far up", { count: 900, read: 400 }, async (p) => {
    await p.until(`${LINE} === 401`);
    assert.ok(await p.get(on(401)));
    assert.equal(await p.get("app.read"), 400);
    assert.ok((await p.get(`parseInt(${JUMP}.innerText)`)) > 450);
  });

  page("new messages are followed, and count as read after two seconds", {}, async (p) => {
    await p.until(AT_END);
    // Its clock says whatever it likes.
    await p.get("app.add(1, { sent: 5 })");
    await p.until(on(301));
    await sleep(1000);
    assert.deepEqual(await p.get("app.saved"), [], "too soon");
    await p.until("app.read === 301");
    await p.get("app.add(1, { sent: 9e9, clocks_differ: true })");
    await p.until(on(302));
    await p.until("app.read === 302");
    assert.equal(await p.get(LINE), 0);
    assert.equal(await p.get(JUMP), null);
  });

  page("a message says that an update shows the rest of it", {}, async (p) => {
    await p.until(AT_END);
    await p.get("app.add(1, { text: 'Poll: pizza?', partly: true })");
    await p.until(on(301));
    const text = (n: number) => p.get(`document.querySelector("[data-number='${n}']").innerText`);
    assert.match(await text(301), /Poll: pizza\?\s+Update Tetherless to see all of this/);
    assert.doesNotMatch(await text(300), /Update/);
  });

  page("what they missed is not hidden by a live message that came first", {}, async (p) => {
    await p.until(AT_END);
    await p.get("app.add(1)");
    await p.until(on(301));
    await p.get("app.add(60, { at: 1 })");
    await p.until(`${LINE} === 302`);
    assert.ok(await p.get(on(302)));
    await sleep(SEEN);
    assert.equal(await p.get("app.read"), 300);
    assert.ok(await p.get(on(302)), "it stays there");
    await p.get("app.add(1)");
    await sleep(300);
    assert.ok(await p.get(on(302)));
  });

  page("a busy chat stops before it pushes away something unseen", {}, async (p) => {
    await p.until(AT_END);
    await p.get(`(async () => {
      for (let i = 0; i < 8; i++) {
        app.add(5);
        await new Promise((done) => setTimeout(done, 10));
      }
    })()`);
    // On a slow PC, they may have had time to see the first ones.
    await p.until(`${LINE} > 300 && app.read === ${LINE} - 1`);
    const line = await p.get<number>(LINE);
    assert.ok(await p.get(on(line)));
    await sleep(SEEN);
    assert.deepEqual(await p.get(`[${LINE}, app.read]`), [line, line - 1]);
    assert.ok(await p.get(JUMP + " !== null"));
  });

  page("nothing counts as read while they use another window", {}, async (p) => {
    await p.until(AT_END);
    await p.get("app.use(false)");
    await p.get("app.add(40)");
    await p.until(`${LINE} === 301`);
    await sleep(SEEN);
    assert.ok(await p.get(AT_END), "it still follows");
    assert.deepEqual(await p.get("app.saved"), []);
    await p.get("app.use(true)");
    await p.until(on(301));
    assert.equal(await p.get(LINE), 301);
    assert.deepEqual(await p.get("app.saved"), []);
  });

  // Windows can say that the page has the keyboard there, and nothing when that ends.
  page("a window behind another is not in use, whatever the page thinks", { front: false, focus: true }, async (p) => {
    await p.until(AT_END);
    await p.until("app.using === null");
    await p.get("app.add(1)");
    await p.until(on(301));
    await sleep(SEEN);
    assert.deepEqual(await p.get("[app.using, app.saved]"), [null, []]);
    // Nor does it look as if they could type there.
    const BOX = `document.querySelector("main textarea")`;
    const LOOKS = `[getComputedStyle(${BOX}).caretColor, getComputedStyle(${BOX}).outlineColor]`;
    const NONE = "rgba(0, 0, 0, 0)";
    await p.get(`${BOX}.focus()`);
    assert.deepEqual(await p.get(LOOKS), [NONE, NONE]);
    await p.get("app.front = true");
    await p.until("app.using === FIRST && app.read === 301");
    assert.equal(await p.get(`${LOOKS}.includes("${NONE}")`), false);
    assert.ok(await p.get(`document.activeElement === ${BOX}`), "they can type at once");
    await p.get("app.front = false");
    await p.until("app.using === null");
    await p.get("app.add(1)");
    await sleep(SEEN);
    assert.equal(await p.get("app.read"), 301);
  });

  page("a window that just opened in front is in use without a click", { focus: false }, async (p) => {
    await p.until(AT_END);
    await p.get("app.add(1)");
    await p.until("app.using === FIRST && app.read === 301");
  });

  page("a smaller window does not mark anything as read", { height: 900 }, async (p) => {
    await p.until(AT_END);
    await p.get("app.add(8)");
    await p.until(on(308));
    await p.size(420);
    await p.until(`${LINE} === 301`);
    await sleep(SEEN);
    assert.equal(await p.get("app.read"), 300);
    await p.size(900);
    await p.until("app.read === 308");
  });

  page("the jump button goes to the end", { count: 900, read: 400 }, async (p) => {
    await p.until(`${LINE} === 401`);
    await p.click(JUMP);
    await p.until(`${on(900)} && ${AT_END}`);
    await p.until("app.read === 900");
    assert.equal(await p.get(JUMP), null);
    await p.wheel(-600);
    await p.until(JUMP);
    assert.equal(await p.get(`${JUMP}.innerText.trim()`), "", "nothing is new");
  });

  page("a jump that fails marks nothing as read, and is finished later", { count: 900, read: 400 }, async (p) => {
    await p.until(`${LINE} === 401`);
    await p.get(`app.fail.add("messages")`);
    await p.click(JUMP);
    await p.until(notice("It keeps trying"));
    await sleep(SEEN);
    assert.deepEqual(await p.get("app.saved"), []);
    await p.get("app.fail.clear()");
    await p.until(`${on(900)} && app.read === 900`);
  });

  page("a jump that is answered too late marks nothing as read", { count: 900, read: 400 }, async (p) => {
    await p.until(`${LINE} === 401`);
    await p.get(`app.hold.add("messages")`);
    await p.click(JUMP);
    await p.until(notice("not answering"));
    // They give up and read on from where they are.
    await p.wheel(100);
    await p.get("app.answer()");
    await p.until(`!${notice("not answering")}`);
    await sleep(SEEN);
    assert.deepEqual(await p.get("app.saved"), []);
    assert.ok(await p.get(JUMP + " !== null"));
    // Later they come near the end, but not to it.
    const loaded = `document.querySelector('li[data-number="900"]')`;
    await p.until(`${loaded} || (() => {
      const list = ${LIST};
      list.scrollTop = list.scrollHeight - list.clientHeight - 200;
    })()`);
    assert.ok(!(await p.get(AT_END)));
    assert.deepEqual(await p.get("app.saved"), []);
  });

  page("the first missed message is still found if the answer comes too late", { count: 900 }, async (p) => {
    await p.until(AT_END);
    await p.get("app.use(false)");
    await p.get("app.add(400)");
    await p.until(on(1300));
    await p.get(`app.hold.add("messages")`);
    await p.get("app.use(true)");
    await p.until(notice("not answering"));
    await p.get("app.answer()");
    await p.until(`${LINE} === 901 && ${on(901)}`);
    await sleep(SEEN);
    assert.equal(await p.get("app.read"), 900);
  });

  page("the last thing they pressed counts", { count: 900, read: 400 }, async (p) => {
    await p.until(`${LINE} === 401`);
    const late = await p.get("app.add(1, { at: 700, late: true })");
    await p.until(SHOW);
    await p.get(`${JUMP}.click(), ${SHOW}.click()`);
    await p.until(on(late));
    await sleep(SEEN);
    assert.deepEqual(await p.get("app.saved"), [], "the jump was replaced");
    assert.ok(await p.get(on(late)));

    const second = await p.get("app.add(1, { at: 700, late: true })");
    await p.until(SHOW);
    await p.get(`${SHOW}.click(), ${JUMP}.click()`);
    await p.until(`${on(900)} && ${AT_END}`);
    await sleep(500);
    assert.ok(await p.get(AT_END), "Show was replaced");
    assert.ok(!(await p.get(on(second))));
  });

  page("a late message near the end does not make the others count as read", { read: 280 }, async (p) => {
    await p.until(`${LINE} === 281`);
    const late = await p.get("app.add(1, { at: 2, late: true })");
    await p.until(SHOW);
    await p.click(SHOW);
    await p.until(on(late));
    await sleep(SEEN);
    assert.equal(await p.get("app.read"), 280);
  });

  page("sending goes to the end, and the line goes away", { count: 900, read: 400 }, async (p) => {
    await p.until(`${LINE} === 401`);
    await p.write("hello");
    await p.until(`${on(901)} && ${LINE} === 0`);
    await p.until("app.read === 900");
  });

  page("what comes while a message is being sent does not count as read", {}, async (p) => {
    await p.until(AT_END);
    await p.get(`app.hold.add("send")`);
    await p.write("slow");
    await p.until("app.held.length === 1");
    await p.get("app.use(false)");
    await p.get("app.add(40)");
    await p.until(`${LINE} === 301`);
    await p.get("app.answer()");
    await p.until(`${LIST}.innerText.includes("slow")`);
    await sleep(300);
    assert.deepEqual(await p.get("app.saved"), []);
    await p.get("app.use(true)");
    await p.until(`${LINE} === 301 && ${on(301)}`);
    assert.ok(await p.get(`${JUMP} !== null`));
  });

  page("scrolling cancels a jump, even just as the list changes size", { count: 900, read: 400 }, async (p) => {
    await p.until(`${LINE} === 401`);
    await p.get(`app.hold.add("messages")`);
    await p.click(JUMP);
    await p.until("app.held.length > 0");
    // In one step, so that the page hears of both at once.
    await p.get(`${LIST}.style.marginBottom = "60px", ${LIST}.scrollTop += 200`);
    await sleep(200);
    await p.get("app.answer()");
    await sleep(500);
    assert.deepEqual(await p.get("app.saved"), []);
    assert.ok(await p.get(`${JUMP} !== null`));
  });

  page("scrolling cancels going to the line", { count: 900 }, async (p) => {
    await p.until(AT_END);
    await p.get("app.use(false)");
    await p.get("app.add(400)");
    await p.until(on(1300));
    await p.get(`app.hold.add("messages")`);
    await p.get("app.use(true)");
    await p.until("app.held.length > 0");
    // The first answer says where the line is. The one with that part has to wait.
    await p.get(`app.answer(), app.hold.add("messages")`);
    await p.until("app.held.length > 0");
    await p.wheel(-300);
    await p.get("app.answer()");
    await sleep(500);
    assert.ok(await p.get(`Boolean(document.querySelector('li[data-number="1290"]'))`));
    assert.ok(!(await p.get(on(901))));
    assert.deepEqual(await p.get("app.saved"), []);
  });

  page("they are told if a late message could not be marked as seen", { fail: ["saw_late"] }, async (p) => {
    await p.until(AT_END);
    await p.get("app.add(1, { at: 200, late: true })");
    await p.until(SHOW);
    await p.click(SHOW);
    await p.until(notice("the notice may come back later"));
  });

  page("sending also removes a line that is still loaded", { read: 285 }, async (p) => {
    await p.until(`${LINE} === 286`);
    await p.write("hello");
    await p.until(`${on(301)} && app.read === 300`);
    await p.until(`${LINE} === 0`);
    assert.ok(await p.get(`Boolean(document.querySelector('li[data-number="286"]'))`));
  });

  page("a jump replaced by a late message near the end marks nothing as read", { read: 220 }, async (p) => {
    await p.until(`${LINE} === 221`);
    const late = await p.get("app.add(1, { at: 30, late: true })");
    await p.until(SHOW);
    await p.get(`${JUMP}.click(), ${SHOW}.click()`);
    await p.until(on(late));
    await sleep(SEEN);
    assert.deepEqual(await p.get("app.saved"), []);
  });

  page("what they read is saved as soon as that works", { fail: ["read_up_to"] }, async (p) => {
    await p.until(AT_END);
    await p.get("app.add(1)");
    await p.until(notice("messages you have read may say"));
    // This works, but it says nothing about the other.
    await p.get("app.add(1, { at: 200, late: true })");
    await p.until(SHOW);
    await p.click(SHOW);
    await p.until("app.unseenLate.length === 0");
    await sleep(200);
    assert.ok(await p.get(notice("messages you have read may say")));
    const tries = await p.get("app.tries");
    await p.until(`app.tries > ${tries}`);
    await p.get("app.fail.clear()");
    await p.until("app.read === 301");
    await p.until(`!${notice("messages you have read may say")}`);
  });

  page("new messages still come if the window cannot listen", { fail: ["plugin:event|listen"] }, async (p) => {
    await p.until(notice("a few seconds"));
    await p.get("app.add(1)");
    await p.until(on(301));
    await p.get("app.fail.clear()");
    await p.until(`!${notice("a few seconds")}`);
  });

  /** This moves the buttons above it, so a click just as it shows would miss them. */
  const SLOW = `document.querySelector("main").innerText.includes("The app is not answering")`;

  page("closing asks first if a message is unsent", {}, async (p) => {
    await p.get(`app.hold.add("send")`);
    await p.write("one");
    await p.write("two");
    await p.until(`app.unsent && ${notice("Sending 2 messages")}`);
    await p.until(SLOW);
    await p.get(`app.fire("closing")`);
    await p.until(notice("If you close now"));
    await p.click(`document.querySelector(".closing button")`);
    await p.until(`!${notice("If you close now")}`);
    assert.equal(await p.get("app.closed"), false);
    assert.equal(await p.get("document.activeElement.tagName"), "TEXTAREA", "they can write on");
    await p.get(`app.fire("closing")`);
    await p.until(notice("If you close now"));
    await p.click(`document.querySelector(".closing button:last-child")`);
    await p.until("app.closed");
    await p.get("app.answer()");
    await p.until(`!app.unsent && !${notice("If you close now")}`);
  });

  const shows = (text: string) => `document.querySelector(".start, dialog")?.innerText.includes(${JSON.stringify(text)})`;

  page("someone in no group can make one, after saying so twice", { group: "none" }, async (p) => {
    await p.until(shows("Welcome to Tetherless"));
    await p.press("Make a group");
    await p.until(shows("Make a new group?"));
    assert.ok(!(await p.get("app.asked")).includes("make_group"), "not yet");
    await p.press("Back");
    await p.press("Make a group");
    await p.press("Make the group");
    await p.until(notice("Your group is ready. Nobody else is in it yet."));
    assert.equal(await p.get(`document.querySelector(".start")`), null);
    assert.equal(await p.get(`document.activeElement.ariaLabel`), "Message");
    await p.press("OK");
    await p.until(`!${notice("Your group is ready")}`);
  });

  page("joining says what is wrong and keeps the invite", { group: "none" }, async (p) => {
    await p.press("Join a group");
    await p.press("Join");
    await p.until(shows("Paste an invite first."));
    assert.ok(!(await p.get("app.asked")).includes("join"));
    await p.get(`(app.joins = "This invite has expired.", document.querySelector(".start textarea").focus())`);
    await p.type("tetherless0:x");
    await p.until(`!${shows("Paste an invite first.")}`);
    await p.press("Join");
    await p.until(shows("This invite has expired."));
    assert.equal(await p.get(`document.querySelector(".start textarea").value`), "tetherless0:x");
    await p.get("app.joins = true");
    await p.key("Enter", 13);
    await p.until(notice("You are in the group. You can see messages from now on, not older ones."));
    assert.ok(await p.get(`document.querySelector(".members").innerText.includes("Owner, code not checked")`));
    assert.ok(!(await p.get(`document.querySelector(".members").innerText`)).includes("Invite someone"));
  });

  page("joining can be stopped and tried again", { group: "none" }, async (p) => {
    await p.press("Join a group");
    await p.get(`app.joins = "wait"`);
    await p.type("tetherless0:x");
    await p.key("Enter", 13);
    await p.until(shows("Joining…"));
    await p.press("Stop");
    await p.until(shows("Paste the invite your friend sent you."));
    assert.equal(await p.get(`document.querySelector(".start .error").innerText`), "");
    await p.get("app.joins = true");
    await p.press("Join");
    await p.until(notice("You are in the group."));
  });

  page("someone who cannot reach anyone can use a new invite", { read: 300, height: 900 }, async (p) => {
    await p.until(on(300));
    await p.press("Settings");
    await p.until(`document.querySelector(".settings")?.innerText.includes("Can't reach anyone?")`);
    await p.press("Use a new invite");
    await p.until(shows("If you were removed, this lets you back in."));
    await p.press("Back");
    await p.until(on(300));
    await p.press("Settings");
    await p.until(`document.querySelector(".settings")?.innerText.includes("Can't reach anyone?")`);
    await p.press("Use a new invite");
    await p.get(`app.joins = "wait"`);
    await p.type("tetherless0:x");
    await p.key("Enter", 13);
    await p.until(shows("Joining…"));
    // First they hear that they were removed. That must not stop it.
    await p.get(`(Object.assign(app, { group: "removed", can_write: false }), app.fire("changed"))`);
    await p.until(`document.querySelectorAll("li[data-number]").length === 0`);
    assert.ok(await p.get(shows("Joining…")));
    assert.ok(!(await p.get("app.asked")).includes("stop_joining"));
    await p.get(`(Object.assign(app, { group: "in", can_write: true }), app.stop = undefined, app.joined(true))`);
    await p.until(notice("You are back in the group."));
    await p.until(on(300));
    await p.get(`app.fire("changed")`);
    assert.equal(await p.get(notice("says that you are in the group.")), false, "one note is enough");
  });

  page("someone whose app never heard that they were removed is told once that they are in", { height: 900 }, async (p) => {
    const again = async () => {
      await p.press("Settings");
      await p.press("Use a new invite");
      await p.until(shows("If you were removed, this lets you back in."));
      await p.type("tetherless0:x");
      await p.key("Enter", 13);
    };
    await p.until(on(300));
    await again();
    await p.until(notice("says that you are in the group."));
    // Their app catches up only now.
    await p.get(`(app.group = "removed", app.fire("changed"))`);
    await p.until(shows("You were removed from the group"));
    await p.get(`(app.group = "in", app.fire("changed"))`);
    await p.until(notice("You are back in the group."));
    assert.equal(await p.get(notice("says that you are in the group.")), false);
  });

  page("someone who uses an invite again sees one note that they are in", { group: "none", height: 900 }, async (p) => {
    await p.press("Join a group");
    await p.type("tetherless0:x");
    await p.key("Enter", 13);
    await p.until(notice("You are in the group."));
    for (let time = 0; time < 2; time++) {
      await p.press("Settings");
      await p.press("Use a new invite");
      await p.until(shows("If you were removed, this lets you back in."));
      await p.type("tetherless0:x");
      await p.key("Enter", 13);
      await p.until(notice("says that you are in the group."));
      assert.equal((await p.get(`document.querySelector(".chat").innerText.match(/you are in the group/gi)`)).length, 1);
    }
  });

  page("someone who was removed sees no chat, and gets it back if they are let in", { read: 299 }, async (p) => {
    await p.until(on(300));
    await p.get(`document.querySelector("main textarea").focus()`);
    await p.type("half");
    await p.get(`(Object.assign(app, { group: "removed", can_write: false }), app.fire("changed"))`);
    await p.until(shows("You were removed from the group"));
    assert.ok(await p.get(shows("will be deleted from this PC between ")));
    await p.until(`document.querySelectorAll("li[data-number]").length === 0`);
    // The app is told just after the page has changed.
    await p.until("app.using === null");
    await p.press("Join a group");
    await p.press("Back");
    await p.press("Join a group");
    await p.type("tetherless0:x");
    await p.press("Join");
    await p.until(notice("You are back in the group."));
    await p.until(on(300));
    assert.equal(await p.get(`document.querySelector("main textarea").value`), "half");
  });

  page("someone who was removed can delete the chat, after saying so twice", { group: "removed" }, async (p) => {
    await p.press("Make a group");
    await p.until(shows("Delete the old messages now?"));
    assert.equal(await p.get("document.activeElement.innerText"), "Back", "Enter deletes nothing");
    await p.press("Back");
    await p.press("Delete now");
    await p.until(shows("This cannot be undone."));
    assert.ok(!(await p.get("app.asked")).includes("delete_group"), "not yet");
    await p.press("Delete now");
    await p.until(shows("Welcome to Tetherless"));
    await p.press("Make a group");
    await p.press("Make the group");
    await p.until(notice("Your group is ready."));
  });

  page("nothing about a deleted chat is left, and a draft for it does not keep the window open", { fail: ["send"] }, async (p) => {
    await p.get(`document.querySelector("main textarea").focus()`);
    await p.type("secret");
    await p.key("Enter", 13);
    await p.until("app.unsent");
    await p.get(`(app.people = [...app.people, app.person("zed", { invited_by: "sam" })], app.fire("changed"))`);
    await p.until(notice("zed joined."));
    await p.get(`(Object.assign(app, { group: "removed", can_write: false }), app.fire("changed"))`);
    await p.until("!app.unsent");
    await p.press("Delete now");
    await p.press("Delete now");
    await p.press("Make a group");
    await p.press("Make the group");
    await p.until(notice("Your group is ready."));
    assert.equal(await p.get(`document.querySelector("main textarea").value`), "");
    const left = `[...document.querySelectorAll("main .notice, main .error")].map((e) => e.innerText).join()`;
    assert.ok(!/zed|secret|Not sent/.test(await p.get(left)), await p.get(left));
  });

  page("an invite is copied by the app, and its text never comes here", {}, async (p) => {
    await p.get(`(app.can_invite = true, app.fire("changed"))`);
    await p.press("Invite someone");
    await p.until(shows("Invite copied"));
    assert.ok(await p.get(shows("tomorrow")));
    assert.equal(await p.get("app.copied"), "i1");
    await p.get("app.copied = null");
    await p.press("Copy again");
    await p.until(shows("Copied."));
    assert.equal(await p.get("app.copied"), "i1");
    await p.key("Escape", 27);
    await p.until(`!document.querySelector("dialog")`);
    await p.until(`app.asked.includes("forget_invite")`);
    const listed = `document.querySelector(".invites").innerText.includes("Invite 1")`;
    await p.until(listed);
    await p.press("Cancel");
    await p.until(`!${listed}`);
    assert.deepEqual(await p.get("app.invites"), []);
  });

  page("an invite that could not be copied says so", {}, async (p) => {
    await p.get(`(app.can_invite = true, app.copies = false, app.fire("changed"))`);
    await p.press("Invite someone");
    await p.until(shows("It could not be copied."));
    assert.ok(!(await p.get(shows("Invite copied"))));
    await p.get("app.copies = true");
    await p.press("Copy");
    await p.until(shows("Invite copied"));
    assert.ok(!(await p.get(shows("It could not be copied."))));
    await p.press("Cancel this invite");
    await p.until(`!document.querySelector("dialog") && app.invites.length === 0`);
  });

  page("an invite that was used closes its popup, and everyone hears who joined", {}, async (p) => {
    await p.get(`(Object.assign(app, { can_invite: true, people: [app.person("me", { you: true })] }), app.fire("changed"))`);
    await p.press("Invite someone");
    await p.until(shows("Invite copied"));
    // The list has it.
    await p.until(`document.querySelector(".invites li")`);
    await p.get(`(app.invites = [], app.people.push(app.person("4c1e 9a07", { invited_by: "You" })), app.fire("changed"))`);
    await p.until(`!document.querySelector("dialog")`);
    await p.until(notice("4c1e 9a07 joined. You invited them."));
    assert.ok(await p.get(`document.querySelector(".members").innerText.includes("Invited by you")`));
  });

  /** The button beside someone's name, and the open menu. */
  const more = (name: string) => `document.querySelector('[aria-label="Change ${name}"]')`;
  const menu = `document.querySelector(".menu:popover-open")`;
  const members = `[
    app.person("me", { you: true, role: "owner" }),
    app.person("Bob", { role: "admin", can: ["demote", "remove"], link: "relay", ping: 1234 }),
    app.person("Cara", { can: ["promote", "remove"], invited_by: "Bob" }),
    app.person("Dan"),
  ]`;
  type Page = Awaited<ReturnType<typeof browser.open>>;
  async function choose(p: Page, name: string, words: string) {
    await p.until(more(name));
    await p.click(more(name));
    await p.until(menu);
    await p.click(`[...${menu}.querySelectorAll("button")].find((b) => b.innerText === ${JSON.stringify(words)})`);
    await p.until(`document.querySelector("dialog[open]")`);
    assert.ok(!(await p.get(menu)), "only one thing in front");
  }

  page("someone is only changed after saying yes", {}, async (p) => {
    await p.get(`(app.people = ${members}, app.fire("changed"))`);
    await choose(p, "Cara", "Make admin");
    await p.until(shows("Make Cara an admin?"));
    await p.press("Cancel");
    await p.until(`!document.querySelector("dialog")`);
    assert.deepEqual(await p.get("app.changes"), []);
    assert.equal(await p.get(`document.activeElement === ${more("Cara")}`), true, "the keyboard goes back");

    await choose(p, "Cara", "Make admin");
    await p.press("Make admin");
    await p.until(`!document.querySelector("dialog")`);
    await choose(p, "Bob", "Take away admin role");
    await p.until(shows("Take away Bob\u2019s admin role?"));
    assert.ok(!(await p.get(shows("also undoes"))));
    await p.press("Take away");
    await p.until(`!document.querySelector("dialog")`);
    await choose(p, "Cara", "Remove from group");
    await p.until(shows("All unused invites are cancelled"));
    assert.equal(await p.get("document.activeElement.innerText"), "Cancel", "Enter alone removes nobody");
    await p.press("Remove");
    await p.until(`!document.querySelector("dialog") && !${more("Cara")}`);
    assert.deepEqual(await p.get("app.changes"), [["Cara", "promote"], ["Bob", "demote"], ["Cara", "remove"]]);
  });

  /** Above the chat. */
  const codes = `document.querySelector(".codes")`;

  page("people compare safety numbers, and can take that back", {}, async (p) => {
    await p.until(`document.querySelector(".chat header")`);
    assert.equal(await p.get(codes), null, "there is nobody else");
    await p.get(`(app.people = ${members}, app.fire("changed"))`);
    await p.until(`${codes}?.innerText === "3 codes to check"`);
    await p.click(codes);
    await p.until(shows("Safety numbers"));
    await p.click(`document.querySelector('[aria-label="Check the number with Bob"]')`);
    await p.until(shows("Safety number with Bob"));
    const number = await p.get(`app.people[1].number`);
    assert.equal(await p.get(`[...document.querySelectorAll(".digits span")].map((s) => s.innerText).join(" ")`), number);
    assert.equal(await p.get("document.activeElement.innerText"), "Cancel", "Enter alone says nothing");
    await p.press("Cancel");
    await p.until(`!document.querySelector("dialog")`);
    assert.equal(await p.get("app.people.some((one) => one.checked)"), false);

    await choose(p, "Bob", "Check safety number");
    await p.press("They match");
    await p.until(`!document.querySelector("dialog") && ${codes}.innerText === "2 codes to check"`);
    assert.deepEqual(await p.get("app.people.filter((one) => one.checked).map((one) => one.id)"), ["Bob"]);
    await choose(p, "Bob", "Show safety number");
    await p.until(shows("You have checked this"));
    await p.press("Mark as not checked");
    await p.until(`!document.querySelector("dialog") && ${codes}.innerText === "3 codes to check"`);

    // With one left, it goes straight there.
    await p.get(`(app.people[1].checked = app.people[2].checked = true, app.fire("changed"))`);
    await p.until(`${codes}.innerText === "1 code to check"`);
    await p.click(codes);
    await p.until(shows("Safety number with Dan"));
    await p.get('app.fail.add("set_checked")');
    await p.press("They match");
    await p.until(shows("the disk is full"));
    await p.get('app.fail.delete("set_checked")');
    await p.press("They match");
    await p.until(`!document.querySelector("dialog") && ${codes}.innerText === "All codes checked"`);

    // They leave while the question is open.
    await choose(p, "Dan", "Show safety number");
    await p.get(`(app.people.pop(), app.fire("changed"))`);
    await p.until(`!document.querySelector("dialog")`);
  });

  page("nobody changes the group while nobody would hear of it", {}, async (p) => {
    await p.get(`(Object.assign(app, { people: ${members}, company: "nobody", can_change_channels: true }), app.fire("changed"))`);
    const off = `document.querySelector("dialog button.main").disabled`;
    await choose(p, "Cara", "Remove from group");
    await p.until(shows("You are not connected to anyone"));
    assert.equal(await p.get(off), true);
    // Someone comes while they read that.
    await p.get(`(app.company = "no_admin", app.fire("changed"))`);
    await p.until(shows("Nobody else who can change the group"));
    assert.ok(await p.get(shows("If this can wait")));
    // Words that are only there for screen readers are one dot wide and high.
    assert.ok((await p.get<number>(`document.querySelector("dialog .heard").offsetHeight`)) > 20, "it can be seen");
    assert.equal(await p.get(off), false, "it may be urgent");
    // And goes again just as they are about to press it.
    await p.get(`document.querySelector("dialog button.main").focus()`);
    await p.get(`(app.company = "nobody", app.fire("changed"))`);
    await p.until(shows("You are not connected to anyone"));
    await p.until(`document.activeElement.innerText === "Cancel"`);
    await p.get(`(app.company = "nobody_for_long", app.fire("changed"))`);
    await p.until(shows("Nobody in the group has answered for over a week"));
    assert.equal(await p.get(off), false, "they may never come back");
    await p.get(`(app.company = "enough", app.fire("changed"))`);
    await p.until(`!document.querySelector("dialog .heard")`);
    await p.press("Cancel");

    await p.get(`(app.company = "nobody", app.channel("m", "movies"), app.channel("o", "old"), app.drop("o".repeat(32)))`);
    await p.click(`document.querySelector('[aria-label="Make a channel"]')`);
    await p.until(shows("You are not connected to anyone"));
    await p.type("plans");
    assert.equal(await p.get(off), true);
    await p.press("Cancel");
    for (const what of ["Rename", "Delete"]) {
      await p.until(`!document.querySelector("dialog")`);
      await choose(p, "# movies", what);
      await p.until(shows("You are not connected to anyone"));
      if (what === "Rename") await p.type("films");
      assert.equal(await p.get(off), true, what);
      await p.press("Cancel");
    }
    await p.until(`!document.querySelector("dialog")`);
    await p.click(`document.querySelector(".toggle.deleted")`);
    await p.until(shows("You are not connected to anyone"));
    assert.equal(await p.get(`document.querySelector('[aria-label="Bring back # old"]').disabled`), true);
  });

  page("nobody is told to wait for the one they want to remove", {}, async (p) => {
    await p.get(`(Object.assign(app, { people: ${members}, company: "no_admin" }), app.fire("changed"))`);
    await choose(p, "Bob", "Remove from group");
    await p.until(shows("Nobody else who can change the group"));
    assert.ok(!(await p.get(shows("If this can wait"))));
  });

  page("whom a former admin let in is said once they are out", {}, async (p) => {
    await p.get(`(app.people = ${members}, app.people[1].invited = ["Cara"], app.people[1].maybe_invited = ["Dan"], app.fire("changed"))`);
    await choose(p, "Bob", "Remove from group");
    await p.press("Cancel");
    await p.until(`!document.querySelector("dialog")`);
    assert.ok(!(await p.get(notice("had invited"))), "nothing happened");
    await choose(p, "Bob", "Remove from group");
    await p.press("Remove");
    await p.until(notice("Bob had invited Cara. Bob may have let in Dan, but the app cannot tell for certain. Make sure that you know who each of them is."));
  });

  page("everyone else has the button, and the menu fits", { height: 420 }, async (p) => {
    await p.get(`(app.people = ${members}, app.fire("changed"))`);
    await p.until(more("Bob"));
    assert.equal(await p.get(`document.querySelectorAll(".members .more").length`), 3);
    for (const width of [1100, 640]) {
      await p.size(420, width);
      for (const name of ["Bob", "Cara"]) {
        await p.click(more(name));
        await p.until(`${menu} && ${more(name)}.getAttribute("aria-expanded") === "true"`);
        const inside = `(() => { const r = ${menu}.getBoundingClientRect();
          return r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight; })()`;
        assert.ok(await p.get(inside), `${name} at ${width}`);
        const beside = `(() => { const [r, b] = [${menu}, ${more(name)}].map((one) => one.getBoundingClientRect());
          return Math.abs(r.right - b.right) < 2 && (Math.abs(r.top - b.bottom - 4) < 2 || Math.abs(b.top - r.bottom - 4) < 2); })()`;
        assert.ok(await p.get(beside), `${name} at ${width}`);
        await p.key("Escape", 27);
        await p.until(`!${menu}`);
        assert.equal(await p.get(`document.activeElement === ${more(name)}`), true);
      }
      assert.ok(await p.get(`(() => { const l = document.querySelector(".members"); return l.scrollWidth <= l.clientWidth; })()`));
      const apart = `[...document.querySelectorAll(".members li")].every((one) => {
        const boxes = [...one.querySelectorAll(".name, .link, .more, .role")].map((part) => part.getBoundingClientRect());
        return boxes.every((a, i) => a.width >= 10 && boxes.every((b, j) => i === j || a.right <= b.left + 5 || b.right <= a.left + 5
          || a.bottom <= b.top + 1 || b.bottom <= a.top + 1));
      })`;
      assert.ok(await p.get(apart), `nothing covers anything at ${width}`);
    }
  });

  page("the menu is in its place from the start", {}, async (p) => {
    await p.get(`(app.people = ${members}, app.fire("changed"))`);
    await p.until(more("Bob"));
    const right = await p.get(`(${more("Bob")}.click(), Math.abs(${menu}.getBoundingClientRect().right - ${more("Bob")}.getBoundingClientRect().right))`);
    assert.ok(right < 2, `${right} px away`);
  });

  page("the question goes away if it no longer applies, and says why if it fails", {}, async (p) => {
    await p.get(`(app.people = ${members}, app.fire("changed"))`);
    await choose(p, "Cara", "Remove from group");
    await p.get(`app.fail.add("change_member")`);
    await p.press("Remove");
    await p.until(`document.querySelector("dialog .error").innerText !== ""`);
    assert.equal(await p.get(`document.querySelector("dialog .main").disabled`), false);
    // Someone else was faster.
    await p.get(`(app.people = app.people.filter((one) => one.id !== "Cara"), app.fire("changed"))`);
    await p.until(`!document.querySelector("dialog")`);
    await p.get(`(app.people = ${members}, app.fire("changed"))`);
    await p.until(more("Cara"));
    assert.ok(!(await p.get(`document.querySelector("dialog")`)), "it does not come back by itself");
  });

  page("whoever said yes hears if it fails, even after Escape", {}, async (p) => {
    await p.get(`(app.people = ${members}, app.fire("changed"))`);
    await choose(p, "Cara", "Remove from group");
    await p.get(`(app.hold.add("change_member"), app.fail.add("change_member"))`);
    await p.press("Remove");
    await p.until(`document.querySelector("dialog .main").disabled`);
    for (let i = 0; i < 3; i++) await p.key("Escape", 27);
    await p.click(`document.querySelector("dialog .plain")`);
    // The browser may close it anyway, and then it opens again a moment later.
    await p.until(`document.querySelector("dialog").open`);
    await p.get("app.answer()");
    await p.until(`document.querySelector("dialog .error").innerText !== ""`);
    await p.key("Escape", 27);
    await p.until(`!document.querySelector("dialog")`);
  });

  page("a new message does not close the menu", {}, async (p) => {
    await p.get(`(app.people = ${members}, app.fire("changed"))`);
    await p.until(more("Bob"));
    await p.click(more("Bob"));
    await p.until(menu);
    await p.get(`document.querySelector(".chat ol").addEventListener("scroll", () => (window.scrolled = true))`);
    await p.get(`app.add(5, { text: "a long one ".repeat(60) })`);
    await p.until("window.scrolled");
    await p.get("new Promise((done) => setTimeout(done, 200))");
    assert.ok(await p.get(`Boolean(${menu})`));
  });

  page("they are told if it undoes something", {}, async (p) => {
    await p.get(`(app.people = ${members}, app.people[1].undoes = true, app.fire("changed"))`);
    for (const change of ["Take away admin role", "Remove from group"]) {
      await choose(p, "Bob", change);
      await p.until(shows("also undoes recent changes"));
      await p.press("Cancel");
      await p.until(`!document.querySelector("dialog")`);
    }
  });

  page("new keys after a removal are said for a moment", {}, async (p) => {
    const strip = `document.querySelector(".rolling p")`;
    await p.until(`document.querySelector("li[data-number]")`);
    assert.equal(await p.get(strip), null);
    const place = `document.querySelector(".messages ol").getBoundingClientRect().top`;
    const top = await p.get(place);
    await p.get(`(app.rolled = 1, app.fire("changed"))`);
    await p.until(strip);
    assert.equal(await p.get(`${strip}.innerText`), "Rolling to new keys");
    assert.equal(await p.get(place), top, "the chat stays where it is");
    await p.get(`app.fire("changed")`);
    await p.until(`!${strip}`);
    await p.get(`app.fire("changed")`);
    assert.equal(await p.get(strip), null, "once");
    await p.get(`(app.rolled = 2, app.fire("changed"))`);
    await p.until(strip);
  });

  page("cancelled invites are told about once", {}, async (p) => {
    await p.get(`(app.cancelled = 2, app.fire("changed"))`);
    await p.until(notice("your 2 unused invites were cancelled. Only the owner"));
    await p.get(`(app.can_invite = true, app.fire("changed"))`);
    await p.until(notice("Make a new one if you still need it."));
    await p.press("OK");
    await p.until(`!${notice("unused invites were cancelled")}`);
    assert.equal(await p.get("app.cancelled"), 0);
  });

  page("someone who was away for long is told once what is missing, in each channel", {}, async (p) => {
    const at = new Date(2026, 5, 3, 12).getTime() / 1000;
    const plans = await p.get(`app.channel("a", "plans", 3)`);
    await p.get(`(app.channels[1].missed = ${at}, app.fire("changed"))`);
    await p.until(`document.querySelectorAll(".channel").length === 2`);
    assert.equal(await p.get(notice("Welcome back")), false, "nothing is missing in this one");
    await p.get(`[...document.querySelectorAll(".channel")].find((b) => b.textContent.includes("plans")).click()`);
    await p.until(notice("Welcome back. Messages before "));
    const words = (await p.get(`document.querySelector(".missed").textContent`)) as string;
    assert.match(words, /before (3 June|June 3) aren\u2019t available/);
    await p.get(`app.fail.add("saw_missed")`);
    await p.press("OK");
    await p.until(notice("This could not be saved: the disk is full"));
    assert.ok(await p.get(`!!document.querySelector(".missed")`), "it was not saved");
    await p.get(`(app.fail.clear(), document.querySelector(".missed button").click())`);
    await p.until(`!document.querySelector(".missed")`);
    assert.equal(await p.get(`app.channels.find((one) => one.id === "${plans}").missed`), null);
  });

  page("whoever could remove someone is asked if they are still in the group", {}, async (p) => {
    await p.get(`(app.people = [app.person("me", { you: true }), app.person("sam", { can: ["remove"] }), app.person("mia")],
      app.quiet = [{ id: "sam", name: "Sam" }, { id: "mia", name: "Mia" }], app.fire("changed"))`);
    await p.until(notice("Sam hasn\u2019t been online for 3 months. Are they still part of the group?"));
    assert.equal(await p.get(notice("Mia hasn")), false, "one at a time");
    assert.ok(!((await p.get(`document.querySelector(".quiet").textContent`)) as string).includes("emove"));
    // The list may be hidden.
    await p.press("Members");
    await p.until(`!document.querySelector(".members")`);
    await p.press("Manage");
    await p.until(`document.querySelector('[data-person="sam"] .menu')?.matches(":popover-open")`);
    assert.deepEqual(await p.get("app.changes"), [], "nothing happens by itself");
    await p.get(`document.querySelector('[data-person="sam"] .menu').hidePopover()`);
    await p.press("Still here");
    await p.until(notice("Mia hasn\u2019t been online"));
    assert.deepEqual(await p.get("app.quiet.map((one) => one.id)"), ["mia"]);
  });

  page("a popup does not hide the question about an unsent message", {}, async (p) => {
    await p.get(`(app.can_invite = true, app.hold.add("send"), app.fire("changed"))`);
    await p.write("hello");
    await p.until("app.unsent");
    await p.until(SLOW);
    await p.press("Invite someone");
    await p.until(shows("Invite copied"));
    await p.get(`app.fire("closing")`);
    await p.until(notice("If you close now, it may be lost."));
    assert.equal(await p.get(`document.querySelector("dialog")`), null);
    await p.press("Keep open");
    await p.until(`!${notice("If you close now")}`);
    await p.get("app.answer()");
  });

  page("an invite that comes after the question does not cover it", {}, async (p) => {
    await p.get(`(app.can_invite = true, app.hold.add("send"), app.fire("changed"))`);
    await p.write("hello");
    await p.until("app.unsent");
    await p.get(`app.hold.add("invite")`);
    await p.press("Invite someone");
    await p.until("app.held.length === 2");
    await p.get(`app.fire("closing")`);
    await p.until(notice("If you close now, it may be lost."));
    // Only the invite is answered.
    await p.get(`(app.hold.delete("invite"), app.held.splice(1)[0]())`);
    await p.until(`app.asked.includes("forget_invite")`);
    assert.equal(await p.get(`document.querySelector("dialog")`), null);
    await p.until(notice("An invite was copied. It is in the list of unused invites."));
    await p.get("app.answer()");
  });

  page("the keyboard is not lost when something in front of the chat goes away", {}, async (p) => {
    const has = `document.activeElement.innerText`;
    await p.get(`(app.can_invite = true, app.fire("changed"))`);
    await p.press("Invite someone");
    await p.until(shows("Invite copied"));
    await p.until(`document.querySelector(".invites li")`);
    await p.get(`(app.invites = [], app.fire("changed"))`);
    await p.until(`!document.querySelector("dialog")`);
    assert.equal(await p.get(has), "Invite someone");
  });

  const channel = (name: string) =>
    `[...document.querySelectorAll(".channels .channel")].find((b) => b.querySelector(".name").innerText === ${JSON.stringify(name)})`;
  const HEADER = `document.querySelector(".chat header h2").innerText`;
  const TEXTS = `[...document.querySelectorAll("li[data-number] p")].map((l) => l.innerText)`;
  /** Opens the menu beside a channel, and picks something. */
  async function change(p: Page, name: string, what: string) {
    const row = `${channel(name)}.closest("li")`;
    await p.until(channel(name));
    await p.click(`${row}.querySelector(".more")`);
    const button = `[...${row}.querySelectorAll(".menu button")].find((b) => b.innerText === ${JSON.stringify(what)})`;
    await p.until(`${button}.getBoundingClientRect().width`);
    await p.click(button);
  }

  page("each channel has its own chat, line and draft", {}, async (p) => {
    await p.until(AT_END);
    const id = await p.get(`app.channel("a", "games", 60, { read: 340, unread: 20 })`);
    await p.until(channel("games"));
    assert.equal(await p.get(`${channel("games")}.querySelector(".count").innerText`), "20");
    await p.get(`document.querySelector("main textarea").focus()`);
    await p.type("for general");
    await p.click(channel("games"));
    await p.until(`${LINE} === 341`);
    assert.equal(await p.get(HEADER), "# games");
    assert.ok(await p.get(on(341)));
    assert.ok(await p.get(`${TEXTS}.every((text) => text.startsWith("games"))`));
    await p.until(`app.using === ${JSON.stringify(id)}`);
    // The keyboard is there already, and the box is empty.
    assert.equal(await p.get(`document.activeElement === document.querySelector("main textarea")`), true);
    await p.write("hello games");
    await p.until(`${TEXTS}.at(-1) === "hello games"`);
    await p.until(`app.rooms["${id}"].read === 360`);
    assert.equal(await p.get("app.read"), 300);
    await p.click(channel("general"));
    await p.until(on(300));
    assert.equal(await p.get(`document.querySelector("main textarea").value`), "for general");
    assert.equal(await p.get(`${TEXTS}.includes("hello games")`), false);
    // What comes in the other one does not show up here, and is not read.
    await p.get(`app.add(1, { channel: "${id}" })`);
    await sleep(SEEN);
    assert.deepEqual(await p.get(`[app.read, app.rooms["${id}"].read, ${LINE}]`), [300, 360, 0]);
  });

  page("an answer for the channel they left does not show up in another", {}, async (p) => {
    await p.until(AT_END);
    await p.get(`app.channel("a", "games", 5)`);
    await p.until(channel("games"));
    // It asks for the messages in general, and is answered after they left.
    await p.get(`(app.hold.add("messages"), app.fire("changed"))`);
    await p.until("app.held.length === 1");
    await p.click(channel("games"));
    await p.until(`${HEADER} === "# games"`);
    await p.get("app.answer()");
    await p.until(`${TEXTS}.length === 5`);
    assert.ok(await p.get(`${TEXTS}.every((text) => text.startsWith("games"))`));
    assert.equal(await p.get("app.read"), 300);
  });

  page("a notification opens its channel, also from the settings", {}, async (p) => {
    await p.until(AT_END);
    const id = await p.get(`app.channel("a", "games", 5)`);
    await p.until(channel("games"));
    await p.press("Settings");
    await p.until("app.using === null");
    await p.get(`app.fire("shown", "${id}")`);
    await p.until(`${HEADER} === "# games" && app.using === "${id}"`);
    // Just bringing the window back stays where they were.
    await p.get(`app.fire("shown")`);
    await sleep(200);
    assert.equal(await p.get(HEADER), "# games");
  });

  page("only those who may see the buttons for channels", {}, async (p) => {
    await p.until(channel("general"));
    assert.equal(await p.get(`document.querySelectorAll(".side .top .more, .side .deleted").length`), 0);
    assert.equal(await p.get(`document.querySelector(".channels .menu").textContent`), "Mute");
    await p.get(`(app.can_change_channels = true, app.fire("changed"))`);
    await p.until(`document.querySelector(".side .top .more")`);
    assert.equal(await p.get(`document.querySelector(".channels .menu").textContent`), "MuteRename", "the first one cannot be deleted");
  });

  page("a channel is made, renamed, deleted and brought back", {}, async (p) => {
    await p.get(`(app.can_change_channels = true, app.fire("changed"))`);
    await p.until(`document.querySelector(".side .top .more")`);
    await p.click(`document.querySelector(".side .top .more")`);
    await p.until(shows("Make a channel"));
    assert.ok(await p.get(`document.querySelector("dialog .main").disabled`), "it needs a name");
    await p.type("general");
    await p.key("Enter", 13);
    await p.until(shows("There is already a channel with this name."));
    await p.get(`document.querySelector("dialog input").select()`);
    await p.type("films");
    await p.key("Enter", 13);
    await p.until(`!document.querySelector("dialog") && ${HEADER} === "# films"`);
    await p.write("seen it?");
    await p.until(`${TEXTS}.at(-1) === "seen it?"`);

    await change(p, "films", "Rename");
    await p.until(shows("Rename # films"));
    await p.type("movies");
    await p.key("Enter", 13);
    await p.until(`!document.querySelector("dialog") && ${HEADER} === "# movies"`);

    await change(p, "movies", "Delete");
    await p.until(shows("Delete # movies?"));
    // Enter alone must not delete anything.
    await p.key("Enter", 13);
    await p.until(`!document.querySelector("dialog")`);
    assert.ok(await p.get(`Boolean(${channel("movies")})`));
    await change(p, "movies", "Delete");
    await p.press("Delete channel");
    await p.until(`!document.querySelector("dialog") && ${HEADER} === "# general" && !${channel("movies")}`);
    assert.equal(await p.get(notice("was deleted")), false, "they know");

    await p.press("Deleted channels (1)");
    await p.until(shows("# movies"));
    await p.press("Bring back");
    await p.until(channel("movies"));
    await p.until(`!document.querySelector("dialog")`);
    await p.click(channel("movies"));
    await p.until(`${TEXTS}.at(-1) === "seen it?"`);
  });

  page("a channel that someone else deletes says so, and what they wrote comes back with it", {}, async (p) => {
    const id = await p.get(`app.channel("a", "games", 5)`);
    await p.until(channel("games"));
    await p.click(channel("games"));
    await p.until(`${TEXTS}.length === 5`);
    await p.type("half");
    await p.get(`app.drop("${id}")`);
    await p.until(`${HEADER} === "# general" && ${notice("# games was deleted.")}`);
    assert.equal(await p.get(`document.querySelector("main textarea").value`), "");
    assert.ok(await p.get(notice("What you were writing there comes back if the channel does.")));
    await p.get(`app.channel("a", "games")`);
    await p.until(channel("games"));
    assert.equal(await p.get(HEADER), "# general");
    await p.until(`!${notice("was deleted")}`);
    await p.click(channel("games"));
    await p.until(`document.querySelector("main textarea").value === "half"`);
  });

  page("the question about an unsent message goes to its channel", {}, async (p) => {
    await p.get(`app.channel("a", "games", 5)`);
    await p.until(channel("games"));
    await p.get(`app.fail.add("send")`);
    await p.write("lost?");
    await p.until("app.unsent");
    await p.click(channel("games"));
    await p.until(`${channel("general")}.innerText.includes("Not sent")`);
    assert.ok(await p.get("app.unsent"));
    await p.get(`app.fire("closing")`);
    await p.until(`${HEADER} === "# general" && ${notice("If you close now, it may be lost.")}`);
    assert.equal(await p.get(`document.querySelector("main textarea").value`), "lost?");
  });

  page("what could not be sent is not lost with its channel", {}, async (p) => {
    const id = await p.get(`app.channel("a", "games", 5)`);
    await p.until(channel("games"));
    await p.click(channel("games"));
    await p.until(`${TEXTS}.length === 5`);
    await p.get(`app.fail.add("send")`);
    await p.write("long story");
    await p.until("app.unsent");
    await p.get(`app.drop("${id}")`);
    await p.until(`${HEADER} === "# general" && document.querySelector("main textarea").value === "long story"`);
    await p.until(notice("This was not sent. You wrote it in # games, which was deleted."));
    assert.ok(await p.get("app.unsent"), "it still asks before closing");
  });

  page("many channels with long names leave everything in reach", { height: 500 }, async (p) => {
    await p.get(`(app.can_change_channels = true, [..."abcdefghijklmnopqrstuvwxyz"].forEach((id) => app.channel(id, id.repeat(32), 0, { unread: 7 })))`);
    await p.until(`document.querySelectorAll(".channels .channel").length === 27`);
    assert.ok(await p.get(`document.querySelector(".open-settings").getBoundingClientRect().bottom < innerHeight`));
    assert.ok(await p.get(`document.querySelector(".channels").scrollWidth <= document.querySelector(".channels").clientWidth`));
    assert.ok(await p.get(`document.querySelector(".channels").clientHeight > 100`));
    // The new one is the last, and has to be in sight.
    await p.click(`document.querySelector(".side .top .more")`);
    await p.type("newest");
    await p.key("Enter", 13);
    await p.until(`${HEADER} === "# newest" && ${channel("newest")}.getBoundingClientRect().bottom <=
      document.querySelector(".channels").getBoundingClientRect().bottom + 1`);
  });

  page("the channel says how many are unread, and the app knows if they are looking", {}, async (p) => {
    const COUNT = `document.querySelector(".channel .count")?.innerText`;
    await p.until("app.using === FIRST");
    assert.equal(await p.get(COUNT), undefined);
    await p.get("app.use(false)");
    await p.until("app.using === null");
    await p.get("(app.channels[0].unread = 3, app.fire('changed'))");
    await p.until(`${COUNT} === "3"`);
  });

  page("nothing counts as read behind the settings, and the draft stays", {}, async (p) => {
    await p.until(AT_END);
    await p.get(`document.querySelector("main textarea").focus()`);
    await p.type("half");
    await p.press("Settings");
    await p.until("app.using === null");
    assert.equal(await p.get(`document.body.classList.contains("behind")`), false);
    await p.get("app.add(1)");
    await sleep(SEEN);
    assert.deepEqual(await p.get("app.saved"), []);
    await p.press("Back to chat");
    await p.until("app.using === FIRST && app.read === 301");
    assert.equal(await p.get(LINE), 301);
    assert.equal(await p.get(`document.querySelector("main textarea").value`), "half");
    // A click on a notification also leaves the settings.
    await p.press("Settings");
    await p.until(`document.querySelector(".settings")`);
    await p.get("app.fire('shown')");
    await p.until(`!document.querySelector(".settings") && app.using`);
  });

  page("settings are saved, and a failure is not hidden", {}, async (p) => {
    const box = (n: number) => `document.querySelectorAll(".settings input")[${n}]`;
    await p.press("Settings");
    await p.until(box(0));
    await p.click(box(1));
    await p.until("app.settings.sound === false");
    await p.click(box(2));
    await p.until('app.settings.shows === "nothing" && !app.settings.sound');
    // By the clock.
    await p.get("(app.settings = { ...app.settings, on: false }, app.fire('changed'))");
    await p.until(`!${box(0)}.checked`);
    await p.get('app.fail.add("change_settings")');
    await p.click(box(6));
    await p.until(`document.querySelector(".settings .error").innerText.includes("disk is full")`);
    await p.until(`${box(5)}.checked && !${box(6)}.checked`);
  });

  page("a setting does not go back while it is being saved", {}, async (p) => {
    const box = (n: number) => `document.querySelectorAll(".settings input")[${n}]`;
    await p.press("Settings");
    await p.until(box(0));
    await p.get('app.hold.add("change_settings")');
    await p.click(box(2));
    await p.until("app.held.length === 1");
    // A message comes. What the app would say now is from before the click.
    await p.get("app.fire('changed')");
    await sleep(300);
    assert.ok(await p.get(`${box(2)}.checked`));
    // By the clock, which the page has not heard of.
    await p.get("(app.settings = { ...app.settings, on: false }, app.answer())");
    await p.until('app.settings.shows === "nothing"');
    await p.click(box(1));
    await p.until("app.settings.sound === false");
    assert.deepEqual(await p.get("[app.settings.on, app.settings.shows]"), [false, "nothing"]);
    await p.until(`!${box(0)}.checked`);
  });

  page("an app that does not answer counts nothing as read", {}, async (p) => {
    await p.until("app.using === FIRST");
    await p.get('app.hold.add("using")');
    await p.until("app.held.length === 1");
    await p.get("app.front = false");
    await p.until(`document.body.classList.contains("behind")`);
    await p.get("app.add(1)");
    await sleep(SEEN);
    assert.deepEqual(await p.get("app.saved"), []);
  });

  page("the first X says that the app keeps running", {}, async (p) => {
    await p.until("app.using === FIRST");
    await p.get("app.fire('keeping')");
    await p.press("OK");
    await p.until('app.ended === "hidden" && !document.querySelector("dialog")');
    // `app.front` stays true, as when nothing says that the window is gone. The page asks again later.
    await sleep(1500);
    await p.get("app.add(1)");
    await sleep(SEEN);
    assert.deepEqual(await p.get("app.saved"), []);
    await p.get("app.fire('shown')");
    await p.until("app.read === 301");
    await p.get("app.fire('keeping')");
    await p.press("Quit instead");
    await p.until('app.ended === "quit"');
  });

  page("a choice in the menu by the clock that fails is said at the chat", {}, async (p) => {
    await p.until("app.using === FIRST");
    await p.press("Settings");
    await p.until(`!!document.querySelector(".chat.behind")`);
    const why = "Notifications could not be turned off: This could not be saved.";
    // Trying again does not say it twice.
    for (let n = 0; n < 2; n++) {
      await p.get("app.fire('shown')");
      await p.get(`app.fire("unswitched", ${JSON.stringify(why)})`);
    }
    await p.until(`document.querySelector(".chat:not(.behind) .notice[role=status] p")?.innerText === ${JSON.stringify(why)}`);
    assert.equal(await p.get(`document.querySelectorAll(".notice[role=status] p").length`), 1);
    await p.press("OK");
    await p.until(`!document.querySelector(".notice[role=status]")`);
  });

  const WHY = `document.querySelector("#why")?.innerText`;
  const TITLE = `document.querySelector("dialog h1, .start h1")?.innerText`;
  const field = (n: number) => `document.querySelectorAll(".field input")[${n}]`;
  async function fill(p: Page, ...texts: string[]) {
    for (const [n, text] of texts.entries()) {
      await p.until(field(n));
      await p.get(`${field(n)}.select()`);
      await p.type(text);
    }
  }
  /** It comes before everything else, is red, and is bigger and bolder than the rest. */
  const DANGER = `(() => {
    const at = document.querySelector(".danger");
    const card = at?.closest(".card");
    const [title, rest] = [at?.querySelector("b"), card?.querySelector("li, p:not(.danger p)")];
    if (!title || !rest || card.querySelector("h1").nextElementSibling !== at) return false;
    const [mine, theirs, box] = [title, rest, at].map((one) => getComputedStyle(one));
    const [red, green, blue] = box.borderTopColor.match(/\\d+/g).map(Number);
    return parseFloat(mine.fontSize) >= 1.3 * parseFloat(theirs.fontSize) && Number(mine.fontWeight) >= 700
      && parseFloat(box.fontSize) > parseFloat(theirs.fontSize) && red > 150 && red > 2 * green && red > 2 * blue;
  })()`;

  page("a new user is asked, and no passphrase is already picked", { asks: "choice", group: "none" }, async (p) => {
    await p.until(`${TITLE} === "Do you want a passphrase?"`);
    assert.equal(await p.get(`getComputedStyle(document.querySelector("main")).visibility`), "hidden");
    await p.key("Enter", 13);
    await p.until(`${TITLE} === "Welcome to Tetherless"`);
    assert.equal(await p.get("app.secret"), null);
    await p.press("Make a group");
    await p.until(`${TITLE} === "Make a new group?"`);
    assert.equal(await p.get(`document.querySelector(".danger")`), null);
  });

  page("a new user can choose one, and is warned before making a group", { asks: "choice", group: "none" }, async (p) => {
    await p.until(`document.querySelectorAll("input[name=wants]").length === 2`);
    await p.click(`document.querySelectorAll("input[name=wants]")[1]`);
    await p.press("Continue");
    await p.until(shows("nobody can reset it"));
    assert.equal(await p.get(`document.querySelector(".danger")`), null, "they own nothing yet");
    await fill(p, "seven77", "seven77");
    await p.press("Set passphrase");
    await p.until(`${WHY} === "Use at least 8 characters."`);
    await fill(p, "correct horse", "correct house");
    await p.press("Set passphrase");
    await p.until(`${WHY}.startsWith("The two don't match")`);
    assert.equal(await p.get("app.secret"), null);
    await fill(p, "correct horse", "correct horse");
    await p.press("Set passphrase");
    await p.until(`app.secret === "correct horse"`);
    await p.press("Make a group");
    await p.until(DANGER);
    assert.ok(await p.get(shows("You will own this group")));
  });

  page("a system without another lock always wants one", { asks: "choice", group: "none", always: true }, async (p) => {
    await p.until(`${TITLE} === "Choose a passphrase"`);
    assert.equal(await p.get(shows("Back")), false);
  });

  page("the passphrase opens it, and wrong ones do nothing", { asks: "passphrase", secret: "correct horse" }, async (p) => {
    await p.until(`document.activeElement === ${field(0)}`);
    assert.equal(await p.get(`${field(0)}.type`), "password");
    await p.press("Open");
    await p.until(`${WHY} === "Type your passphrase first."`);
    for (let i = 0; i < 6; i++) {
      await fill(p, `wrong ${i}`);
      await p.press("Open");
      await p.until(`${WHY} === "That passphrase isn't right." && ${field(0)}.value === ""`);
    }
    await fill(p, "correct horse");
    await p.get(`(app.hold.add("unlock"), 0)`);
    await p.press("Open");
    await p.until("app.held.length === 1");
    await p.key("Enter", 13);
    await sleep(200);
    assert.equal(await p.get(`app.asked.filter((what) => what === "unlock").length`), 7, "one at a time");
    await p.get("app.answer()");
    await p.until(`!document.querySelector(".start") && document.querySelector("li[data-number]")`);
    assert.equal(await p.get(`document.querySelector("input[type=password]")`), null);
  });

  page("the small window is as large as each question needs", { asks: "passphrase", secret: "correct horse" }, async (p) => {
    /** Everything is in sight, and it does not take more room than it needs. */
    async function fits() {
      await p.until("app.fits.length");
      await sleep(150);
      const { width, height } = await p.get("app.fits.at(-1)");
      await p.size(height, width);
      await sleep(150);
      const [inside, spare] = await p.get(`(() => {
        const [card, form] = [".card", ".card form"].map((at) => document.querySelector(at));
        const [all, box] = [card, form].map((at) => at.getBoundingClientRect());
        return [card.scrollHeight <= card.clientHeight && all.top >= 0 && all.bottom <= innerHeight, innerHeight - box.height];
      })()`);
      assert.ok(inside && spare < 60, `${width} x ${height}, ${spare} spare`);
      return height;
    }
    const open = await fits();
    // With another scale or font, its height is not a whole number.
    for (const more of [0.2, 0.4, 0.6]) {
      const before = await p.get("app.fits.length");
      await p.get(`(document.querySelector(".card form").lastElementChild.style.marginBottom = "${more}px", 0)`);
      await p.until(`app.fits.length > ${before}`);
      const needs = `48 + document.querySelector(".card form").getBoundingClientRect().height`;
      assert.ok(await p.get(`app.fits.at(-1).height >= ${needs}`), `${more} more`);
    }
    await p.get(`(document.querySelector(".card form").lastElementChild.style.marginBottom = "", 0)`);
    await sleep(100);
    const asked = await p.get("app.fits.length");
    await p.size(120, 480);
    await sleep(150);
    const after = await p.get(`app.fits.slice(${asked})`);
    assert.ok(after.length > 0 && after.every((size: { height: number }) => size.height === open), "also with a scrollbar");
    await p.size(open, 480);
    assert.ok(open < 300, "it starts small");
    await p.press("Open");
    await p.until(WHY);
    await fits();
    await p.press("I forgot it");
    await fits();
    await p.press("Delete and start again");
    assert.ok((await fits()) > open + 100, "it grows");
    await p.press("Cancel");
    assert.equal(await fits(), open, "and shrinks");
    await p.press("I forgot it");
    await p.press("Delete and start again");
    await fill(p, "DELETE");
    await p.press("Delete for good");
    await p.until(`${TITLE} === "Do you want a passphrase?"`);
    await fits();
    await p.click(`document.querySelectorAll("input[name=wants]")[1]`);
    await p.press("Continue");
    await fits();
  });

  page("the question goes away before the window grows", { asks: "passphrase", secret: "correct horse" }, async (p) => {
    const seen = `getComputedStyle(document.querySelector(".card")).opacity === "1"`;
    const blanks = `app.asked.filter((what) => what === "blank").length`;
    await fill(p, "correct horse");
    await p.get(`(app.hold.add("unlock"), 0)`);
    await p.press("Open");
    await p.until("app.held.length === 1");
    await p.until(shows("Opening…"));
    assert.ok(await p.get(`${seen} && ${blanks} === 0`), "not before");
    // They may want nothing to move on its own.
    await p.get("(window.matchMedia = () => ({ matches: true }), 0)");
    await p.get(`app.fire("growing")`);
    await p.until(`${blanks} === 1`);
    await p.until("app.still === true");
    assert.equal(await p.get(seen), false);
    await p.get(`(app.answer(), app.hold.add("home"), 0)`);
    await p.until("app.held.length > 0");
    await sleep(200);
    assert.equal(await p.get(seen), false, "it does not come back");
    await p.get("app.answer()");
    await p.until(`!document.querySelector(".start") && document.querySelector("li[data-number]")`);
  });

  page("a failure is shown, even if the window was about to grow", { asks: "passphrase", secret: "correct horse" }, async (p) => {
    await fill(p, "wrong");
    await p.get(`(app.hold.add("unlock"), 0)`);
    await p.press("Open");
    await p.until("app.held.length === 1");
    await p.get(`app.fire("growing")`);
    await p.until(`getComputedStyle(document.querySelector(".card")).opacity === "0"`);
    await p.get("app.answer()");
    await p.until(`getComputedStyle(document.querySelector(".card")).opacity === "1" && ${WHY}`);
  });

  page("the grown window is not empty if the chat cannot be read", { asks: "passphrase", secret: "correct horse" }, async (p) => {
    await fill(p, "correct horse");
    await p.get(`(app.hold.add("unlock"), 0)`);
    await p.press("Open");
    await p.until("app.held.length === 1");
    await p.get(`app.fire("growing")`);
    await p.until(`getComputedStyle(document.querySelector(".card")).opacity === "0"`);
    await p.get(`(app.fail.add("home"), app.answer())`);
    await p.until(`getComputedStyle(document.querySelector(".card")).opacity === "1" && ${WHY}?.includes("It keeps trying")`);
    await p.get(`(app.fail.delete("home"), 0)`);
    await p.until(`!document.querySelector(".start") && document.querySelector("li[data-number]")`);
  });

  page("the chat waits until the window has grown", { asks: "passphrase", secret: "correct horse" }, async (p) => {
    await fill(p, "correct horse");
    await p.get(`(app.hold.add("unlock"), 0)`);
    await p.press("Open");
    await p.until("app.held.length === 1");
    // The profile is open already, and the page happens to look just now.
    await p.get(`(app.asks = null, app.asked.length = 0, app.fire("changed"))`);
    await p.until(`app.asked.includes("messages")`);
    await sleep(200);
    assert.ok(await p.get(shows("Opening…")), "not in the small window");
    await p.get(`app.fire("growing")`);
    await p.until(`app.asked.includes("blank")`);
    await p.get("app.answer()");
    await p.until(`!document.querySelector(".start") && document.querySelector("li[data-number]")`);
  });

  page("forgetting it takes DELETE to start again", { asks: "passphrase", secret: "correct horse" }, async (p) => {
    await p.press("I forgot it");
    await p.press("Try again");
    await p.press("I forgot it");
    await p.press("Delete and start again");
    await p.until(DANGER);
    assert.ok(await p.get(shows("Do you own your group?")));
    await p.press("Delete for good");
    await p.until(`${WHY}.startsWith("Type DELETE")`);
    await fill(p, "delete");
    await p.press("Delete for good");
    await p.until(`app.asked.filter((what) => what === "start_again").length === 2 && ${WHY}`);
    assert.equal(await p.get("app.asks"), "passphrase");
    await p.press("Cancel");
    await p.until(`${TITLE} === "Type your passphrase"`);
    await p.press("I forgot it");
    await p.press("Delete and start again");
    await fill(p, "DELETE");
    await p.press("Delete for good");
    await p.until(`${TITLE} === "Do you want a passphrase?"`);
  });

  const set = (text: string) => `document.querySelector(".settings").innerText.includes(${JSON.stringify(text)})`;
  const settle = `!document.querySelector("dialog")`;
  const PAIR = `(app.people = [app.person("me", { you: true }), app.person("Sam", { role: "owner" })], app.fire("changed"))`;
  const text = (what: string) => `(document.querySelector("${what}")?.innerText ?? "")`;
  const yes = (p: Page) => p.click(`document.querySelector("dialog button.main")`);

  page("they can leave, keep the chat, and delete it later", {}, async (p) => {
    await p.get(PAIR);
    await p.until(AT_END);
    await p.press("Settings");
    await p.press("Leave group");
    await p.until(`${text("dialog")}.includes("new invite")`);
    await p.press("Cancel");
    await p.until(`!document.querySelector("dialog")`);
    assert.equal(await p.get("app.group"), "in", "nothing happens before they say yes");
    await p.press("Leave group");
    await p.until(`document.querySelector("dialog")`);
    await yes(p);
    await p.until(`app.group === "left" && app.parting.keep && !document.querySelector("dialog")`);
    // The settings say nothing about it, so they close.
    await p.until(notice("You left this group"));
    await p.until(`!document.querySelector(".settings")`);
    await p.until(`document.activeElement?.matches(".notice.problem button")`);
    await p.until(on(300));
    assert.equal(await p.get(`document.querySelector("main textarea")`), null, "nobody can write");
    assert.equal(await p.get(`document.querySelector(".members")`), null);
    // They look at what else they could do, and go back.
    await p.press("Join or make a group");
    await p.until(`${text(".start")}.includes("another group")`);
    await p.press("Back to chat");
    await p.until(`!document.querySelector(".start")`);
    await p.press("Delete this chat");
    await p.until(`document.querySelector("dialog")`);
    await yes(p);
    await p.until(`${text(".start")}.includes("Nobody's app has heard it yet")`);
    assert.equal(await p.get(`app.lines.length`), 0);
    await p.get(`(app.parting = { ...app.parting, told: true }, app.fire("changed"))`);
    await p.until(`${text(".start")}.includes("An admin's app takes you off")`);
    await p.get(`(app.parting = { ...app.parting, by_owner: true }, app.fire("changed"))`);
    await p.until(`${text(".start")}.includes("The owner's app takes you off")`);
    // The app deletes the rest once the others are done.
    await p.get(`(Object.assign(app, { group: "none", parting: null }), app.fire("changed"))`);
    await p.until(`${text(".start")}.includes("Welcome")`);
  });

  page("they can delete the chat as they leave, and are warned if nobody knows", {}, async (p) => {
    await p.get(PAIR);
    await p.press("Settings");
    await p.press("Leave group");
    await p.until(`document.querySelectorAll("dialog input").length === 2`);
    await p.click(`document.querySelectorAll("dialog input")[1]`);
    await yes(p);
    await p.until(`${text(".start")}.includes("You left the group")`);
    await p.press("Make a group");
    await p.until(`${text(".start .danger")}.includes("Nobody has heard")`);
    await p.press("Back");
    // An invite to another group says to do this first, so it must be there without going that way.
    await p.press("Delete now");
    await p.until(`${text(".start .danger")}.includes("Nobody has heard")`);
    await p.press("Delete now");
    await p.until(`app.group === "none" && ${text(".start")}.includes("Welcome")`);
  });

  page("someone who left can come back with an invite", { group: "left", my_name: "Robin" }, async (p) => {
    await p.until(notice("You left this group"));
    await p.press("Join or make a group");
    await p.press("Join a group");
    await p.until(`document.querySelector("#invite")`);
    await p.click(`document.querySelector("#invite")`);
    await p.type("an invite");
    await p.click(`document.querySelector(".start button.main")`);
    await p.until(notice("You are back in the group"));
    assert.ok(await p.get(`document.querySelector("main textarea") !== null`));
  });

  page("Enter alone does not leave the group", {}, async (p) => {
    await p.get(PAIR);
    await p.press("Settings");
    const leave = `[...document.querySelectorAll(".settings button")].find((one) => one.innerText === "Leave group")`;
    await p.until(leave);
    await p.get(`(${leave}.focus(), 0)`);
    await p.key("Enter", 13);
    await p.until(`document.activeElement?.innerText === "Cancel"`);
    await p.key("Enter", 13);
    await p.until(settle);
    await p.press("Leave group");
    await p.until(`document.querySelector("dialog input")`);
    await p.click(`document.querySelectorAll("dialog input")[1]`);
    await p.key("Enter", 13);
    await sleep(200);
    assert.equal(await p.get("app.group"), "in");
    await p.key("Escape", 27);
  });

  page("the page for joining stays while they change their mind", { group: "left", my_name: "Robin" }, async (p) => {
    await p.until(notice("You left this group"));
    await p.press("Join or make a group");
    await p.press("Join a group");
    await p.click(`document.querySelector("#invite")`);
    await p.type("an invite");
    await p.get(`(app.joins = "wait", 0)`);
    await p.click(`document.querySelector(".start button.main")`);
    await p.until("app.joined");
    // They are on the list again, but have no keys yet.
    const people = `[app.person("me", { you: true }), app.person("sam", { role: "owner" })]`;
    await p.get(`(Object.assign(app, { group: "in", parting: null, people: ${people} }), app.fire("changed"))`);
    await sleep(300);
    assert.ok(await p.get(`${text(".start")}.includes("Joining")`));
    assert.ok(!(await p.get(`app.asked.includes("stop_joining")`)));
    assert.ok(!(await p.get(notice("You are back"))));
    await p.get(`(app.can_write = true, app.joined(true), app.fire("changed"))`);
    await p.until(notice("You are back in the group"));
    await p.until(`!document.querySelector(".start")`);
  });

  page("the owner is told why they cannot leave, and can delete a group that only they are in", {}, async (p) => {
    await p.get(`(app.people = [app.person("me", { you: true, role: "owner" }), app.person("Sam")], app.fire("changed"))`);
    await p.press("Settings");
    await p.press("Leave group");
    await p.until(`${text(".settings")}.includes("cannot leave it yet")`);
    assert.equal(await p.get(`document.querySelector("dialog")`), null);
    await p.get(`(app.people = app.people.slice(0, 1), app.fire("changed"))`);
    await p.press("Delete group");
    await p.until(`${text("dialog")}.includes("cannot be undone")`);
    await yes(p);
    await p.until(`app.group === "none" && ${text(".start")}.includes("Welcome")`);
  });

  page("the member list says who is leaving", {}, async (p) => {
    await p.get(`(app.people = [app.person("me", { you: true }), app.person("Sam", { leaving: true })], app.fire("changed"))`);
    await p.until(`${text(".members")}.includes("Leaving")`);
  });

  page("the window looks as they chose, and the app remembers it", {}, async (p) => {
    const input = (n: string) => `document.querySelector('.settings input${n}')`;
    await p.until(`document.querySelector("svg.background")`);
    await p.press("Members");
    await p.until(`!document.querySelector(".members") && app.settings.members === false`);
    await p.press("Settings");
    await p.until(input('[type="range"]'));
    await p.click(input('[type="range"]'));
    await p.until("app.settings.dim === 40");
    assert.equal(await p.get(`document.querySelector(".background .dim").getAttribute("opacity")`), "0.4");
    await p.click(`document.querySelectorAll('.settings input[name="background"]')[1]`);
    await p.until(`app.settings.background === "plain" && document.querySelector("div.background.plain")`);
    await p.click(`document.querySelectorAll('.settings input[name="colours"]')[2]`);
    await p.until(`app.settings.colours === "dark"`);
    await p.click(`document.querySelectorAll('.settings input[type="checkbox"]')[2]`);
    await p.until("app.settings.starts === true");
    // An answer from before it was saved must not bring the old look back for a moment.
    const dunes = `document.querySelector("svg.background")`;
    await p.get(`(app.hold.add("home"), app.fire("changed"))`);
    await p.until("app.held.length === 1");
    await p.click(`document.querySelectorAll('.settings input[name="background"]')[0]`);
    await p.until(`app.settings.background === "dunes"`);
    await p.get(`(app.settings.background = "plain", app.held.pop()(), 0)`);
    await p.until("app.held.length === 1");
    await p.get(`(app.settings.background = "dunes", 0)`);
    assert.ok(await p.get(`!!${dunes}`), "it stays");
    await p.get(`(app.hold.clear(), app.held.pop()(), 0)`);
    await p.click(`document.querySelectorAll('.settings input[name="background"]')[1]`);
    await p.until(`app.settings.background === "plain" && document.querySelector("div.background.plain")`);
    // What cannot be saved goes back.
    await p.get(`(app.fail.add("change_settings"), 0)`);
    await p.click(`document.querySelectorAll('.settings input[name="background"]')[0]`);
    await p.until(`document.querySelector("svg.background")`);
    await p.until(`document.querySelector("div.background.plain")`);
    await p.until(`${text(".settings .error")}.includes("This could not be saved")`);
    await p.press("Back to chat");
    await p.until(`!document.querySelector(".settings")`);
    assert.ok(!(await p.get(notice("This could not be saved"))), "they have read it");
    await p.press("Members");
    await p.until(notice("This could not be saved"));
  });

  page("the owner is warned first when turning it on or changing it", {}, async (p) => {
    await p.get(`(app.people = [app.person("me", { you: true, role: "owner" }), app.person("Sam")], app.fire("changed"))`);
    await p.press("Settings");
    await p.press("Turn on");
    await p.until(DANGER);
    assert.ok(await p.get(shows("You own this group")));
    await fill(p, "correct horse", "correct horse");
    await p.get(`(app.hold.add("change_passphrase"), 0)`);
    await p.click(`document.querySelector("dialog button.main")`);
    await p.until("app.held.length === 1");
    // The browser closes a dialog on the second one, whatever the page says.
    for (let i = 0; i < 3; i++) await p.key("Escape", 27);
    await p.until(shows("Keep Tetherless open"));
    await p.get("app.answer()");
    await p.until(`${settle} && app.secret === "correct horse"`);
    await p.until(set("Passphrase turned on."));
    await p.press("Change");
    await p.until(DANGER);
    await fill(p, "wrong one", "battery staple", "battery staple");
    await p.click(`document.querySelector("dialog button.main")`);
    await p.until(`${WHY}.includes("Nothing was changed")`);
    await fill(p, "correct horse");
    await p.click(`document.querySelector("dialog button.main")`);
    await p.until(`${settle} && app.secret === "battery staple"`);
    await p.press("Turn off");
    await p.until(`document.querySelector("dialog")`);
    assert.equal(await p.get(`document.querySelector(".danger")`), null);
    await fill(p, "battery staple");
    await p.click(`document.querySelector("dialog button.main")`);
    await p.until(`${settle} && app.secret === null`);
    await p.until(set("Off. Windows locks your messages"));
  });

  page("a friend who owns nothing gets no owner warning, and can cancel", {}, async (p) => {
    await p.get(`(app.people = [app.person("me", { you: true }), app.person("Sam", { role: "owner" })], app.fire("changed"))`);
    await p.press("Settings");
    await p.press("Turn on");
    await p.until(shows("nobody can reset it"));
    assert.equal(await p.get(`document.querySelector(".danger")`), null);
    await p.key("Escape", 27);
    await p.until(settle);
    await p.press("Turn on");
    await p.press("Cancel");
    await p.until(settle);
    assert.equal(await p.get("app.secret"), null);
  });

  const GO = `document.querySelector("dialog button.main")`;
  page("a backup is saved with a passphrase, and the settings say when", { height: 1000 }, async (p) => {
    await p.press("Settings");
    await p.until(set("No backup yet"));
    await p.press("Save a backup");
    await p.until(shows("can be you"));
    assert.equal(await p.get(`document.querySelector(".danger")`), null);
    await fill(p, "short", "short");
    await p.click(GO);
    await p.until(`${WHY} === "Use at least 8 characters."`);
    await fill(p, "correct horse", "correct horse");
    // They close the question about where it goes.
    await p.get(`(app.picks = null, 0)`);
    await p.click(GO);
    await p.until(`app.backups.length === 1 && !${GO}.disabled`);
    assert.match(await p.get("app.backups[0][1]"), /^\d{4}-\d\d-\d\d$/);
    await p.get(`(app.picks = "my.tetherless", app.hold.add("save_backup"), 0)`);
    await p.click(GO);
    await p.until("app.held.length === 1");
    for (let i = 0; i < 3; i++) await p.key("Escape", 27);
    await p.until(shows("Keep Tetherless open"));
    await p.get("app.answer()");
    await p.until(`${settle} && ${set("Backup saved.")} && ${set("Last backup:")}`);
    assert.deepEqual(await p.get("app.backups.at(-1)"), ["saved", "correct horse", false]);
  });

  page("a backup that fails says so", { height: 1000 }, async (p) => {
    await p.press("Settings");
    await p.press("Save a backup");
    await fill(p, "correct horse", "correct horse");
    await p.get(`(app.fail.add("save_backup"), 0)`);
    await p.click(GO);
    await p.until(`document.querySelector("dialog")?.open && ${WHY}?.includes("disk is full")`);
    assert.ok(await p.get(set("No backup yet")));
  });

  page("moving stops this PC until they use it again", { height: 1000 }, async (p) => {
    await p.press("Settings");
    await p.press("Move to another PC");
    await fill(p, "correct horse", "correct horse");
    await p.click(GO);
    await p.until(`${TITLE} === "Ready to move" && ${settle}`);
    assert.deepEqual(await p.get("app.backups.at(-1)"), ["saved", "correct horse", true]);
    assert.equal(await p.get(`getComputedStyle(document.querySelector("main")).visibility`), "hidden");
    await p.press("Use this PC again");
    await p.until(`!document.querySelector(".start")`);
  });

  page("a copy that was replaced says so, and asks before it takes over", { stopped: "replaced" }, async (p) => {
    await p.until(`${TITLE} === "This profile has moved"`);
    assert.ok(await p.get(shows("If this wasn't you")));
    await p.press("Use this PC instead");
    await p.until(`${TITLE} === "Use this PC instead?"`);
    await p.press("Back");
    await p.press("Use this PC instead");
    await p.press("Use this PC");
    await p.until(`!document.querySelector(".start") && app.stopped === null`);
  });

  page("an owner without an admin is warned, and cannot move", { needs_admin: true, height: 1000 }, async (p) => {
    await p.press("Settings");
    await p.until(set("You can't move yet"));
    assert.ok(await p.get(`[...document.querySelectorAll("button")].find((b) => b.innerText === "Move to another PC").disabled`));
    await p.press("Save a backup");
    await p.until(DANGER);
    assert.ok(await p.get(shows("Choose an admin first")));
  });

  page("a new PC starts from a backup", { asks: "choice", group: "none" }, async (p) => {
    await p.press("I have a backup");
    await p.until(`${TITLE} === "Use a backup"`);
    await p.press("Continue");
    await p.until(`${WHY} === "Choose the file first."`);
    await p.press("Choose file");
    await p.until(shows("my.tetherless"));
    await fill(p, "wrong horse");
    await p.press("Continue");
    await p.until(`${WHY} === "That isn't the passphrase of this backup."`);
    await fill(p, "old horse battery");
    await p.press("Continue");
    await p.until(`${TITLE} === "Do you want a passphrase?"`);
    assert.equal(await p.get(shows("I have a backup")), false);
    await p.press("Back");
    await p.until(`${TITLE} === "Use a backup" && ${field(0)}.value === ""`);
    await fill(p, "old horse battery");
    await p.press("Continue");
    await p.until(`document.querySelectorAll("input[name=wants]").length === 2`);
    await p.click(`document.querySelectorAll("input[name=wants]")[1]`);
    await p.press("Continue");
    await fill(p, "correct horse", "correct horse");
    await p.press("Set passphrase");
    await p.until(`!document.querySelector(".start")`);
    assert.deepEqual(await p.get("app.backups.at(-1)"), ["restored", "old horse battery", "correct horse"]);
  });

  page("someone who clicked past it can still use a backup", { group: "none" }, async (p) => {
    await p.press("I have a backup");
    await p.until(`${TITLE} === "Use a backup"`);
    assert.ok(await p.get(shows("the empty profile on this PC")));
    await p.press("Back");
    await p.press("I have a backup");
    await p.press("Choose file");
    await p.until(shows("my.tetherless"));
    await fill(p, "old horse battery");
    await p.press("Continue");
    await p.until(`${TITLE} === "Do you want a passphrase?" && app.unused`);
    // The disk is full, and by then the empty profile may be gone.
    await p.get(`(app.fail.add("restore"), 0)`);
    await p.press("Continue");
    await p.until(`${WHY}?.includes("disk is full")`);
    await p.get(`(app.asks = "choice", app.fire("changed"))`);
    await sleep(100);
    assert.ok(await p.get(`${WHY}?.includes("disk is full")`));
    await p.get(`(app.fail.clear(), 0)`);
    await p.press("Continue");
    await p.until(`!document.querySelector(".start")`);
    assert.deepEqual(await p.get("app.backups.at(-1)"), ["restored", "old horse battery", null]);
  });

  page("old messages can be read on a PC that stopped", { stopped: "moved" }, async (p) => {
    await p.press("Read old messages");
    await p.until(`!document.querySelector(".start") && ${notice("it gets no new ones")}`);
    assert.equal(await p.get(`getComputedStyle(document.querySelector("main")).visibility`), "visible");
    assert.ok(await p.get(`!!document.querySelector("li[data-number]")`));
    assert.equal(await p.get(`document.querySelector("textarea, .open-settings")`), null);
    await p.click(`document.querySelector(".notice.stopped button")`);
    await p.until(`${TITLE} === "Ready to move"`);
  });

  page("a message that failed is not lost without a word on a PC that stopped", {}, async (p) => {
    await p.get(`(app.fail.add("send"), 0)`);
    await p.type("keep this");
    await p.key("Enter", 13);
    await p.until("app.unsent === true");
    await p.get(`(app.stopped = "replaced", app.fire("changed"))`);
    await p.until(`${TITLE} === "This profile has moved"`);
    assert.equal(await p.get("app.unsent"), true);
    await p.get(`app.fire("closing")`);
    await p.until(`${notice("has not been sent")} && ${notice("keep this")} && !document.querySelector(".start")`);
  });

  page("everyone is told who moved until they know, and a new owner hears about backups", { asks: "choice", group: "none" }, async (p) => {
    await p.press("Continue");
    await p.press("Make a group");
    await p.press("Make the group");
    await p.until(notice("If this PC breaks"));
    await p.press("Not now");
    await p.until(`!${notice("If this PC breaks")}`);
    await p.get(`(app.moves = [{ id: "sam", name: "Sam", number: 1, at: 1790000000 }], app.fire("changed"))`);
    await p.until(notice("Sam moved to another PC"));
    await p.click(`document.querySelector(".notice.moved button")`);
    await p.until(`!${notice("Sam moved")} && app.moves.length === 0`);
  });

  page("a passphrase change that fails says so, wherever they went meanwhile", {}, async (p) => {
    await p.press("Settings");
    await p.press("Turn on");
    await fill(p, "correct horse", "correct horse");
    await p.get(`(app.hold.add("change_passphrase"), app.fail.add("change_passphrase"), 0)`);
    await p.click(`document.querySelector("dialog button.main")`);
    await p.until("app.held.length === 1");
    for (let i = 0; i < 3; i++) await p.key("Escape", 27);
    // They click a notification, which leaves the settings.
    await p.get(`app.fire("shown")`);
    await p.until(`!document.querySelector(".settings")`);
    await p.get("app.answer()");
    await p.until(`document.querySelector("dialog")?.open && ${WHY}?.includes("disk is full")`);
    await p.get(`(app.fail.clear(), 0)`);
    await p.click(`document.querySelector("dialog button.main")`);
    await p.until(`${settle} && ${notice("Passphrase turned on.")}`);
  });

  page("the passphrase button does not move away while the settings load", {}, async (p) => {
    await p.get(`(app.hold.add("saved_settings"), 0)`);
    await p.press("Settings");
    await p.until("app.held.length === 1");
    await sleep(100);
    assert.equal(await p.get(set("Turn on")), false);
    await p.get("app.answer()");
    await p.until(set("Turn on"));
  });

  const PEOPLE = `(app.people = [app.person("me", { you: true }), app.person("aa11", { name: "Sam" }),
    app.person("bb22", { name: "Sally" }), app.person("cc33", { name: "Ben" })], app.fire("changed"))`;
  const BOX = `document.querySelector("main textarea")`;
  const PICK = `[...document.querySelectorAll(".people li")].map((li) => li.innerText.trim().split("\\n").pop())`;
  const CHOSEN = `document.getElementById(${BOX}.getAttribute("aria-activedescendant"))?.innerText.trim().split("\\n").pop()`;
  const last = (part: string) => `document.querySelector("li[data-number]:last-of-type ${part}")`;

  page("an @ offers the members, and the app is told whom they picked", {}, async (p) => {
    await p.get(PEOPLE);
    await p.until(`document.querySelectorAll(".members .name").length === 4`);
    // The style of something else once had the same name as the dot before this.
    assert.ok(await p.get(`[...document.querySelectorAll(".members li")].every((li) => li.getBoundingClientRect().height < 75)`));
    await p.get(`${BOX}.focus()`);
    await p.type("hi @");
    await p.until(`${PICK}.join() === "Sam,Sally,Ben"`);
    const box = `(() => { const [r, list] = [document.querySelector(".people"), ${LIST}].map((one) => one.getBoundingClientRect());
      return r.top > list.top && r.bottom <= ${BOX}.getBoundingClientRect().top && r.right <= list.right; })()`;
    assert.ok(await p.get(box), "it is above the box");
    await p.key("ArrowUp", 38);
    await p.until(`${CHOSEN} === "Ben"`);
    await p.key("ArrowDown", 40);
    await p.type("sa");
    await p.until(`${PICK}.join() === "Sam,Sally"`);
    await p.key("ArrowDown", 40);
    await p.until(`${CHOSEN} === "Sally"`);
    await p.key("Enter", 13);
    await p.until(`${BOX}.value === "hi @Sally "`);
    assert.deepEqual(await p.get("app.sent"), [], "Enter only picked");
    await p.type("and @be");
    await p.until(`${PICK}.join() === "Ben"`);
    await p.click(`document.querySelector(".people li")`);
    await p.until(`${BOX}.value === "hi @Sally and @Ben "`);
    // Once they close the list, Enter sends.
    await p.type("not @s");
    await p.until(`${PICK}.length === 2`);
    await p.key("Escape", 27);
    await p.until(`${PICK}.length === 0`);
    await p.key("Enter", 13);
    await p.until("app.sent.length === 1");
    assert.deepEqual(await p.get("app.sent[0]"), ["hi @bb22 and @cc33 not @s", null]);
    await p.until(`${last("p")}?.innerText === "hi @Sally and @Ben not @s"`);
    assert.equal(await p.get(`document.querySelectorAll("li[data-number]:last-of-type .mention").length`), 2);
    // It goes away with the keyboard.
    await p.type("@");
    await p.until(`${PICK}.length === 3`);
    await p.click(`document.querySelector(".chat h2")`);
    await p.until(`${PICK}.length === 0`);
  });

  /** Puts a name in the place of what is in the field. */
  async function fillName(p: Page, name: string) {
    await p.until(NAME);
    await p.get(`${NAME}.select()`);
    await p.type(name);
  }
  const NAME = `document.querySelector(".field input")`;
  const label = (number: number) => `document.querySelector("li[data-number='${number}'] .body").innerText`;

  page("a new user chooses a name before they join or make a group", { group: "none", my_name: null }, async (p) => {
    await p.press("Join a group");
    await p.until(shows("What should friends call you?"));
    assert.equal(await p.get(`document.activeElement === ${NAME}`), true);
    await p.press("Join");
    await p.until(shows("Choose a name first."));
    await p.type("...");
    await p.get(`document.querySelector("#invite").focus()`);
    await p.type("tetherless0:x");
    await p.press("Join");
    await p.until(shows("A name needs a letter or number in it"));
    assert.ok(!(await p.get("app.asked")).includes("join"), "nobody hears of them yet");
    await p.press("Back");
    await p.press("Make a group");
    await fillName(p, "Ann");
    await p.press("Make the group");
    await p.until(notice("Your group is ready."));
    assert.deepEqual(await p.get("[app.my_name, app.asked.indexOf('set_my_name') < app.asked.indexOf('make_group')]"), ["Ann", true]);
    assert.equal(await p.get(`document.querySelector(".me .name").innerText`), "Ann");
  });

  page("someone in a group without a name is asked, and can say not now", { my_name: null }, async (p) => {
    const ASKS = `document.querySelector(".notice.unnamed")`;
    await p.until(ASKS);
    await p.press("Not now");
    await p.until(`!${ASKS}`);
    await p.until(`document.activeElement === ${BOX}`);
    await p.press("Settings");
    await p.press("Choose a name");
    await fillName(p, "Ann");
    await p.key("Enter", 13);
    await p.until(`!document.querySelector("dialog") && app.my_name === "Ann"`);
    await p.press("Edit name");
    await p.until(`${NAME}.value === "Ann"`);
  });

  const PHOTO = join(import.meta.dirname, "../src-tauri/icons/icon.png");
  const PART = `document.querySelector(".part")`;
  const PICTURES = (where: string) => `[...document.querySelectorAll("${where} .picture img")].filter((i) => i.naturalWidth === 512).length`;
  /** In the settings, they choose a real file. The app behind the page sends it back as it is. */
  async function choosing(p: Page) {
    await p.get(`app.people = [app.person("me", { you: true, chosen: "Robin" }), app.person("sam")], app.fire("changed")`);
    await p.press("Settings");
    await p.until(`document.querySelector(".settings").innerText.includes("Your friends see a letter.")`);
    await p.choose(PHOTO);
    await p.until(`${PART}?.querySelector("img").naturalWidth === 512 && ${PART}.querySelector("img").style.width`);
  }
  const KEYBOARD = (words: string) => `document.activeElement.innerText === "${words}"`;

  page("someone chooses a part of a picture, and it shows wherever their letter was", {}, async (p) => {
    await p.get(`app.lines.at(-1).author = "me"`);
    await choosing(p);
    await p.get(`(() => {
      const zoom = document.querySelector("dialog input[type=range]");
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(zoom, "2");
      zoom.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await p.until(`${PART}.querySelector("img").style.width === "480px"`);
    // To the left edge, and then back a little with the keyboard.
    await p.drag(PART, 200);
    await p.until(`${PART}.querySelector("img").style.left === "0px"`);
    await p.get(`${PART}.focus()`);
    await p.key("ArrowLeft", 37);
    await p.until(`${PART}.querySelector("img").style.left === "-8px"`);
    await p.press("Save");
    await p.until(`!document.querySelector("dialog")`);
    assert.deepEqual(await p.get("app.parts"), ["9,128,256"]);
    await p.until(`${PICTURES(".me")} === 1 && ${PICTURES(".settings")} === 1 && ${PICTURES(".members")} === 1`);
    await p.press("Back to chat");
    await p.until(`${PICTURES(".chat")} === 1`);
    assert.equal(await p.get(`app.asked.filter((name) => name === "picture").length`), 1, "it is loaded once");

    await p.press("Settings");
    await p.press("Remove picture");
    await p.press("Yes, remove it");
    await p.until(`${PICTURES("main")} === 0 && document.querySelector(".me .picture").innerText === "R"`);
  });

  page("the keyboard stays where it was around choosing a picture", { fail: [] }, async (p) => {
    await p.get(`app.fail.add("open_picture")`);
    await p.get(`app.people = [app.person("me", { you: true, chosen: "Robin" }), app.person("sam")], app.fire("changed")`);
    await p.press("Settings");
    await p.until(`document.querySelector(".settings").innerText.includes("Your friends see a letter.")`);
    const focus = (words: string) =>
      p.get(`[...document.querySelectorAll(".settings button")].find((b) => b.innerText === "${words}").focus()`);
    await focus("Choose picture");
    await p.choose(PHOTO);
    await p.until(`[...document.querySelectorAll(".settings .error")].some((e) => e.innerText.includes("the disk is full"))`);
    assert.ok(await p.get(KEYBOARD("Choose picture")), "after a file that did not open");

    await p.get(`app.fail.delete("open_picture")`);
    await p.choose(PHOTO);
    await p.until(`${PART}?.querySelector("img").style.width`);
    // Enter alone must not show it to everyone.
    assert.ok(await p.get(KEYBOARD("Cancel")));
    await p.key("Enter", 13);
    await p.until(`!document.querySelector("dialog")`);
    assert.deepEqual(await p.get("app.parts"), []);
    assert.ok(await p.get(KEYBOARD("Choose picture")), "after Cancel");

    await p.choose(PHOTO);
    await p.until(`${PART}?.querySelector("img").style.width`);
    await p.press("Save");
    await p.until(`!document.querySelector("dialog") && ${KEYBOARD("Change picture")}`);

    await focus("Remove picture");
    await p.press("Remove picture");
    await p.press("Cancel");
    await p.until(`!document.querySelector("dialog") && ${KEYBOARD("Remove picture")}`);
    await p.press("Remove picture");
    await p.press("Yes, remove it");
    await p.until(`!document.querySelector("dialog") && ${KEYBOARD("Choose picture")}`);
  });

  page("a picture that did not load is tried again", {}, async (p) => {
    await choosing(p);
    await p.get(`app.fail.add("picture")`);
    await p.press("Save");
    await p.until(`app.asked.includes("picture")`);
    assert.equal(await p.get(PICTURES("main")), 0);
    await p.get(`app.fail.delete("picture")`);
    await p.until(`${PICTURES(".me")} === 1 && ${PICTURES(".settings")} === 1 && ${PICTURES(".members")} === 1`);
  });

  page("a friend's new picture takes the place of the old one", {}, async (p) => {
    await choosing(p);
    await p.press("Save");
    await p.until(`${PICTURES(".members")} === 1`);
    const show = (key: string) =>
      p.get(`(app.pictures.sam = ${key ? "app.pictures.me" : "new Uint8Array([1, 2, 3])"}, app.people[1].picture = "${key || "bad"}", app.fire("changed"))`);
    await show("1");
    await p.until(`${PICTURES(".members")} === 2`);
    await show("");
    await p.until(`${PICTURES(".members")} === 1 && document.querySelectorAll(".members .picture")[1].innerText === "S"`);
    await show("3");
    await p.until(`${PICTURES(".members")} === 2`);
  });

  page("a picture that cannot be used says why", { fail: ["set_my_picture"] }, async (p) => {
    await choosing(p);
    await p.press("Save");
    await p.until(`document.querySelector("dialog .error").innerText.includes("the disk is full")`);
    await p.press("Cancel");
    // What it said is in the settings too, until it has closed.
    await p.until(`!document.querySelector("dialog")`);
    await p.get(`app.fail.add("open_picture")`);
    await p.choose(PHOTO);
    await p.until(`[...document.querySelectorAll(".settings .error")].some((e) => e.innerText.includes("the disk is full"))`);
    assert.ok(await p.get(`!document.querySelector("dialog")`));
  });

  page("the keyboard is in the box after choosing a name from the notice", { my_name: null }, async (p) => {
    await p.press("Choose a name");
    await fillName(p, "Ann");
    await p.press("Save");
    await p.until(`!document.querySelector("dialog, .notice.unnamed")`);
    await p.until(`document.activeElement === ${BOX}`);
  });

  page("a name that is refused can be changed at once", { my_name: null, fail: ["set_my_name"] }, async (p) => {
    const box = (words: string) =>
      p.get<{ left: number; top: number }>(
        `(({ left, top }) => ({ left, top }))([...document.querySelectorAll(".unnamed button")].find((b) => b.innerText === "${words}").getBoundingClientRect())`,
      );
    for (let width = 640; width <= 1400; width += 20) {
      await p.size(700, width);
      assert.equal((await box("Choose a name")).top, (await box("Not now")).top, `${width} wide`);
    }
    await p.press("Choose a name");
    await fillName(p, "Ann");
    await p.press("Save");
    await p.until(`document.querySelector("dialog .error").innerText !== ""`);
    await p.until(`document.activeElement === ${NAME}`);
  });

  page("nobody can go back while their name is saved just before joining", { group: "none" }, async (p) => {
    await p.press("Join a group");
    await p.get(`(app.hold.add("set_my_name"), 0)`);
    await p.type("tetherless0:x");
    await p.press("Join");
    await p.until("app.held.length === 1");
    await p.press("Back");
    await p.get("app.answer()");
    await p.until(notice("You are in the group."));
  });

  page("a nickname is set and taken away, and the name they chose can still be seen", {}, async (p) => {
    await p.get(`(app.people = [app.person("me", { you: true }), app.person("aa11", { name: "Sam", chosen: "Sam" })], app.fire("changed"))`);
    await choose(p, "Sam", "Set nickname");
    await p.until(shows("They call themselves Sam."));
    await fillName(p, "Sammy");
    await p.press("Save");
    await p.until(more("Sammy"));
    assert.ok(await p.get(`document.querySelector(".members").innerText.includes("Calls themselves: Sam")`));
    await choose(p, "Sammy", "Change nickname");
    await p.until(`${NAME}.value === "Sammy"`);
    await p.get(`${NAME}.select()`);
    await p.key("Delete", 46);
    await p.until(`${NAME}.value === ""`);
    await p.press("Save");
    await p.until(more("Sam"));
  });

  page("someone who left can still be given a nickname", {}, async (p) => {
    const LEFT = `document.querySelector(".left")`;
    await p.get(`(app.people = [app.person("me", { you: true })], app.fire("changed"))`);
    await p.until(`!document.querySelector(".members button.more")`);
    assert.equal(await p.get(LEFT), null);
    const gone = (more: string) => `{ id: "aa11", name: "Rude", chosen: "Rude", unclear: false, nicknamed: false, ${more} }`;
    await p.get(`(app.left = [${gone("")}], app.fire("changed"))`);
    await p.until(`${LEFT}?.innerText.toLowerCase().includes("left the group, 1")`);
    await choose(p, "Rude", "Set nickname");
    await fillName(p, "Bob");
    await p.press("Save");
    await p.until(`!document.querySelector("dialog") && ${LEFT}.innerText.includes("Called themselves: Rude")`);
    assert.equal(await p.get(`${LEFT}.querySelector(".name").innerText`), "Bob");
  });

  page("names that look alike are marked wherever it matters", {}, async (p) => {
    await p.get(`(app.people = [app.person("me", { you: true }),
      app.person("aa11", { name: "Sam", unclear: true, can: ["remove"] }), app.person("bb22", { name: "S\u0430m", unclear: true })],
      app.add(1, { author: "bb22", name: "S\u0430m", unclear: true }))`);
    await p.until(`${label(301)}.includes("Similar name, check the code: bb22")`);
    assert.ok(!(await p.get(`${label(300)}.includes("Similar")`)));
    await p.until(`document.querySelectorAll(".members .unclear").length === 2`);
    await choose(p, "Sam (aa11)", "Remove from group");
    await p.until(shows("Remove Sam (aa11) from the group?"));
    await p.press("Cancel");
    await p.get(`${BOX}.focus()`);
    await p.type("@sam");
    await p.until(`document.querySelector(".people")?.innerText.includes("Sam (aa11)")`);
    await p.key("Enter", 13);
    await p.until(`${BOX}.value === "@aa11 "`);
  });

  const SMILEY = `document.querySelector(".smiley")`;
  const PANEL = `document.querySelector(".emoji:popover-open")`;
  const inPanel = (name: string) => `document.querySelector('.emoji:popover-open button[aria-label="${name}"]')`;
  const SPOT = `[${BOX}.selectionStart, ${BOX}.selectionEnd, document.activeElement === ${BOX}].join()`;

  page("the smiley button puts an emoji where they were typing", {}, async (p) => {
    await p.get(`${BOX}.focus()`);
    await p.type("one three");
    await p.get(`${BOX}.setSelectionRange(3, 4)`);
    await p.click(SMILEY);
    await p.until(inPanel("pizza").replace("pizza", "grinning face"));
    const inside = `(() => { const r = document.querySelector(".emoji").getBoundingClientRect();
      return r.top >= 0 && r.left >= 0 && r.right <= innerWidth && r.bottom <= ${SMILEY}.getBoundingClientRect().top + 1; })()`;
    assert.ok(await p.get(inside), "it is above the button");
    await p.until(`document.activeElement.ariaLabel === "Find an emoji"`);
    await p.click(inPanel("Food and drink"));
    await p.until(inPanel("pizza"));
    await p.click(inPanel("Smileys"));
    await p.click(inPanel("grinning face"));
    await p.until(`!${PANEL} && ${BOX}.value === "one😀three"`);
    await p.until(`${SPOT} === "5,5,true"`);
    await p.until(`app.emoji.recent.join() === "😀"`);

    // With only the keyboard. Enter in the search box must not send the message.
    await p.get(`${SMILEY}.focus()`);
    await p.key("Enter", 13);
    await p.until(`document.activeElement.ariaLabel === "Find an emoji"`);
    await p.key("Enter", 13);
    await p.type("pizz");
    await p.until(`document.querySelector(".emoji .grid button").ariaLabel === "pizza"`);
    await p.key("Enter", 13);
    await p.until(`!${PANEL} && ${BOX}.value === "one😀🍕three"`);
    assert.deepEqual(await p.get("app.sent"), []);
    // Escape goes back to the text.
    await p.click(SMILEY);
    await p.until(PANEL);
    await p.until(`document.querySelector(".emoji h3").innerText === "Used last"`);
    assert.equal(await p.get(`document.querySelector(".emoji .grid").innerText.replace(/\\s/g, "")`), "🍕😀");
    await p.key("ArrowDown", 40);
    await p.key("ArrowRight", 39);
    await p.until(`document.activeElement.ariaLabel === "grinning face"`);
    await p.key("ArrowUp", 38);
    await p.until(`document.activeElement.ariaLabel === "Find an emoji"`);
    await p.key("Escape", 27);
    await p.until(`!${PANEL} && ${SPOT} === "7,7,true"`);
    // The same one again changes nothing, and the next letters go after it.
    await p.get(`${BOX}.setSelectionRange(3, 5)`);
    await p.click(SMILEY);
    await p.until(inPanel("grinning face"));
    await p.click(inPanel("grinning face"));
    await p.until(`!${PANEL} && ${SPOT} === "5,5,true"`);
    await p.get(`${BOX}.setSelectionRange(0, 0)`);
    await p.type("x");
    await p.type("y");
    await p.until(`${BOX}.value === "xyone😀🍕three"`);
    // The button also closes it.
    await p.click(SMILEY);
    await p.until(PANEL);
    await p.click(SMILEY);
    await p.until(`!${PANEL}`);
  });

  page("the skin tone is remembered, and what cannot be saved is said", {}, async (p) => {
    await p.click(SMILEY);
    await p.until(inPanel("Medium"));
    await p.click(inPanel("Medium"));
    await p.until("app.emoji.tone === 3");
    await p.click(inPanel("People"));
    await p.until(`${inPanel("thumbs up")}?.innerText === "👍🏽"`);
    await p.click(inPanel("thumbs up"));
    await p.until(`${BOX}.value === "👍🏽"`);
    // Another channel has a box of its own.
    await p.get(`app.channel("a", "plans", 3)`);
    await p.until(`document.querySelectorAll(".channels .channel").length === 2`);
    await p.click(`document.querySelectorAll(".channels .channel")[1]`);
    await p.until(`${BOX}.value === ""`);
    await p.get(`${BOX}.focus()`);
    await p.type(":thumbs_u");
    await p.until(`document.querySelector(".people .one")?.innerText === "👍🏽"`);
    await p.get(`app.fail.add("saved_emoji")`);
    await p.key("Enter", 13);
    await p.until(`${BOX}.value === "👍🏽 " && ${notice("Your emoji choices could not be saved: the disk is full")}`);
    await p.get(`app.fail.clear()`);
    await p.type(":pizz");
    await p.until(`${PICK}[0] === "pizza"`);
    await p.key("Enter", 13);
    await p.until(`!${notice("could not be saved")}`);
    // A tone that was not saved does not look as if it was.
    await p.click(SMILEY);
    await p.until(inPanel("thumbs up"));
    await p.get(`app.fail.add("saved_emoji")`);
    await p.click(inPanel("Dark"));
    await p.until(notice("could not be saved"));
    assert.equal(await p.get(`${inPanel("Medium")}.ariaPressed`), "true");
  });

  page("typing a colon and a name offers emoji", {}, async (p) => {
    await p.get(`${BOX}.focus()`);
    await p.type("at 10:30 :p");
    assert.equal(await p.get(`${PICK}.length`), 0);
    await p.type("iz");
    await p.until(`${PICK}[0] === "pizza"`);
    await p.key("Enter", 13);
    await p.until(`${BOX}.value === "at 10:30 🍕 "`);
    await p.type(":cat");
    await p.until(`${PICK}.length === 8 && ${CHOSEN} === "cat"`);
    await p.key("Escape", 27);
    await p.until(`${PICK}.length === 0`);
    await p.key("Enter", 13);
    await p.until("app.sent.length === 1");
    assert.equal(await p.get("app.sent[0][0]"), "at 10:30 🍕 :cat");
    // A mention before it stays one.
    await p.get(PEOPLE);
    await p.type("@sam");
    await p.until(`${PICK}.join() === "Sam"`);
    await p.key("Enter", 13);
    await p.type(":pizz");
    await p.until(`${PICK}[0] === "pizza"`);
    await p.click(`document.querySelector(".people li")`);
    await p.until(`${BOX}.value === "@Sam 🍕 "`);
    await p.key("Enter", 13);
    await p.until("app.sent.length === 2");
    assert.equal((await p.get("app.sent[1][0]")).trim(), "@aa11 🍕");
  });

  page("a message of a few emoji is larger", {}, async (p) => {
    const size = `parseFloat(getComputedStyle(${last("p")}).fontSize)`;
    await p.get(`app.add(1, { text: "🍕 👍🏽" })`);
    await p.until(`${last("p")}?.innerText === "🍕 👍🏽" && ${size} === 32`);
    await p.get(`app.add(1, { text: "🍕 yes" })`);
    await p.until(`${last("p")}?.innerText === "🍕 yes" && ${size} === 14`);
    assert.ok(await p.get(AT_END));
  });

  const LINKS = `document.querySelectorAll("li[data-number]:last-of-type a")`;
  const LINK_MENU = `document.querySelector(".menu.at:popover-open")`;
  const OPENED = "app.opened.join(' ')";

  page("a link opens in their browser, and never in the window", {}, async (p) => {
    await p.get(`app.add(1, { text: "see https://a.com/b, @aa11 or www.b.org", mentions: [{ code: "@aa11", name: "Sam", you: false }] })`);
    await p.until(`${LINKS}.length === 2`);
    assert.equal(await p.get(`${last("p")}.innerText`), "see https://a.com/b, @Sam or www.b.org");
    const address = await p.get("location.href");
    assert.equal(await p.get(`document.querySelectorAll("[href]:not(link)").length`), 0, "the browser could visit it by itself");
    await p.click(`${LINKS}[0]`);
    await p.until(`${OPENED} === "https://a.com/b"`);
    // A double click is still one page.
    await p.click(`${LINKS}[1]`);
    await p.click(`${LINKS}[1]`, "left", 2);
    await p.click(`${LINKS}[1]`, "middle");
    await p.until(`${OPENED} === "https://a.com/b https://www.b.org/ https://www.b.org/"`);
    await p.get(`${LINKS}[0].focus()`);
    await p.key("Enter", 13);
    await p.until("app.opened.length === 4");
    // Holding the key down is not for more.
    await p.get(`${LINKS}[0].dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", repeat: true, bubbles: true }))`);
    // Selecting a part of it is not a click.
    await p.drag(`${LINKS}[0]`, 50);
    await p.until("getSelection().toString().length > 2");
    await p.click(`${LINKS}[1]`);
    await p.until("app.opened.length === 5");
    assert.equal(await p.get("app.opened[4]"), "https://www.b.org/");
    assert.equal(await p.get("location.href"), address);
    assert.ok(await p.get(AT_END));
  });

  page("a double click on a link does not hide their browser, or stop the next click", {}, async (p) => {
    await p.get(`app.add(1, { text: "see https://a.com/b or www.b.org" })`);
    await p.until(`${LINKS}.length === 2`);
    const asked = `app.asked.filter((command) => command === "open_link").length`;
    await p.get(`(app.at = [], document.body.addEventListener("click", ({ detail }) => app.at.push([detail, ${asked}])), 1)`);
    // A browser that opens between the clicks would go behind this window again at the second one.
    await p.click(`${LINKS}[0]`);
    await p.click(`${LINKS}[0]`, "left", 2);
    await p.until("app.at.length === 2 && app.opened.length === 1");
    assert.equal(await p.get("app.at.join(' ')"), "1,0 2,1");
    // The double click selected a part of the link.
    await p.until("getSelection().toString().length > 0");
    await p.click(`${LINKS}[0]`);
    await p.until("app.opened.length === 2");
    // Who moves the mouse away will not click again.
    await p.click(`${LINKS}[0]`);
    await p.click(`${LINKS}[1]`, "middle");
    await p.until("app.opened.length === 4");
    assert.equal(await p.get("app.opened.slice(2).join(' ')"), "https://a.com/b https://www.b.org/");
  });

  page("the window is shown once there is something to see", { group: "unknown", patient: true }, async (p) => {
    // It drew the home page once without knowing anything yet.
    await p.until(`app.asked.filter((command) => command === "messages").length > 1`);
    await sleep(100);
    assert.equal(await p.get("app.ready ?? null"), null);
    await p.get(`(app.hold.add("messages"), app.group = "in", app.can_write = true, app.people = [app.person("Bob", {})], app.fire("changed"))`);
    await p.until("app.held.length > 0");
    await sleep(50);
    assert.equal(await p.get("app.ready ?? null"), null, "a group without its messages");
    const painted = `performance.getEntriesByName("first-contentful-paint").length`;
    assert.equal(await p.get(painted), 0, "nothing of it can be seen");
    await p.get("app.answer()");
    await p.until("app.ready");
    assert.equal(await p.get(painted), 1);
    // What they type at once is not lost.
    assert.equal(await p.get("document.activeElement.tagName"), "TEXTAREA");
    assert.match(String(await p.get("app.ready")), /message \d+[^]*Members, [1-9]/);
  });

  page("a chat that was kept after leaving also comes with its messages", { group: "unknown", patient: true }, async (p) => {
    await p.until(`app.asked.filter((command) => command === "messages").length > 1`);
    await p.get(`(app.hold.add("messages"), app.group = "left", app.parting = { keep: true, told: true, done: true, by_owner: false }, app.fire("changed"))`);
    await p.until("app.held.length > 0");
    await sleep(50);
    assert.equal(await p.get("document.documentElement.matches('.drawn')"), false);
    await p.get("app.answer()");
    await p.until("app.ready && document.querySelector('li[data-number]')");
  });

  page("why the app could not start is shown at once", { group: "unknown", broken: "It could not start." }, async (p) => {
    await p.until("app.ready !== undefined");
    assert.match(String(await p.get("app.ready")), /It could not start/);
    assert.ok(Number(await p.get("document.querySelector('.notice.problem').getBoundingClientRect().height")) > 0);
    // Not only because it took too long.
    assert.ok(Number(await p.get(`performance.getEntriesByName("first-contentful-paint")[0].startTime`)) < 700);
  });

  page("the window is not kept back for long", { group: "unknown" }, async (p) => {
    await p.until("app.ready !== undefined && document.documentElement.matches('.drawn')");
  });

  page("the arrow keys reach a link where nobody can answer", {}, async (p) => {
    await p.get(`(app.add(2, { text: "https://a.com/b" }), app.can_write = false, app.fire("changed"))`);
    await p.until(`${LINKS}.length === 1 && !document.querySelector(".reply")`);
    await p.get(`${LINKS}[0].focus()`);
    await p.key("ArrowUp", 38);
    await p.until(`document.activeElement.matches("li[data-number]:nth-last-of-type(2) a")`);
  });

  page("a right-click on a link can open or copy it", {}, async (p) => {
    await p.get(`app.add(1, { text: "https://a.com/b" })`);
    await p.until(`${LINKS}.length === 1`);
    await p.click(`${LINKS}[0]`, "right");
    await p.until(LINK_MENU);
    const inside = `(() => { const r = ${LINK_MENU}.getBoundingClientRect(), a = ${LINKS}[0].getBoundingClientRect();
      return r.left >= a.left && r.left <= a.right && r.top <= a.bottom && r.right <= innerWidth && r.bottom <= innerHeight; })()`;
    assert.ok(await p.get(inside), "it is where they clicked");
    assert.equal(await p.get(`${LINK_MENU}.innerText.trim().split(/\\s*\\n\\s*/).join()`), "Open link,Copy link");
    await p.click(`${LINK_MENU}.querySelectorAll("button")[1]`);
    await p.until(`app.copied === "https://a.com/b" && !document.querySelector(".menu.at")`);
    assert.ok(await p.get(`document.activeElement === ${LINKS}[0]`), "the keyboard goes back to the link");
    assert.equal(await p.get("app.opened.length"), 0);
    await p.click(`${LINKS}[0]`, "right");
    await p.until(LINK_MENU);
    await p.click(`${LINK_MENU}.querySelector("button")`);
    await p.until(`${OPENED} === "https://a.com/b"`);
    // It goes away without a choice, too.
    await p.click(`${LINKS}[0]`, "right");
    await p.until(LINK_MENU);
    await p.key("Escape", 27);
    await p.until(`!document.querySelector(".menu.at")`);
    await p.click(`${LINKS}[0]`, "right");
    await p.until(LINK_MENU);
    await p.wheel(-60);
    await p.until(`!document.querySelector(".menu.at") && document.activeElement === ${LINKS}[0]`);
  });

  // A short chat does not scroll when something comes.
  for (const [what, comes] of [
    ["a message", "app.add(1)"],
    ["a late message above it", "app.add(1, { at: 2, late: true })"],
  ] as const) {
    page(`the menu of a link goes away when ${what} moves the link`, { count: 2 }, async (p) => {
      await p.get(`app.add(1, { text: "https://a.com/b" })`);
      const link = `document.querySelector("li[data-number] a")`;
      await p.until(link);
      await p.click(link, "right");
      await p.until(LINK_MENU);
      const top = await p.get(`${link}.getBoundingClientRect().top`);
      await sleep(300);
      assert.ok(await p.get(`Boolean(${LINK_MENU})`), "it stays while nothing moves");
      await p.get(`(${comes}, 0)`);
      await p.until(`${link}.getBoundingClientRect().top !== ${top}`);
      await p.until(`!document.querySelector(".menu.at") && document.activeElement === ${link}`);
    });
  }

  page("they are told if a link does not open, until the next one does", {}, async (p) => {
    await p.get(`(app.fail.add("open_link"), app.add(1, { text: "https://a.com/b" }))`);
    await p.until(`${LINKS}.length === 1`);
    await p.click(`${LINKS}[0]`);
    await p.until(notice("the disk is full"));
    await p.get(`app.fail.clear()`);
    await p.click(`${LINKS}[0]`);
    await p.until(`app.opened.length === 1 && !${notice("the disk is full")}`);
  });

  page("the whole of a long link can be seen, and letters around it do not turn it", {}, async (p) => {
    await p.size(420, 640);
    await p.get(`app.add(1, { text: "\\u202e\\u05d0 https://a.com/" + "b".repeat(600) })`);
    await p.until(`${LINKS}.length === 1`);
    assert.ok(await p.get(`${LIST}.scrollWidth <= ${LIST}.clientWidth`));
    assert.equal(await p.get(`${LINKS}[0].innerText.length`), 614);
    // Where the first and the last letter of the site are drawn.
    const x = (at: number) => `(() => { const r = document.createRange(); const t = ${LINKS}[0].firstChild;
      r.setStart(t, ${at}); r.setEnd(t, ${at} + 1); return r.getBoundingClientRect().left; })()`;
    assert.ok((await p.get(x(0))) < (await p.get(x(12))));
  });

  page("the emoji are not in front of the question about closing", {}, async (p) => {
    await p.get(`(app.hold.add("send"), 0)`);
    await p.write("slow");
    await p.until("app.unsent");
    await p.until(SLOW);
    await p.click(SMILEY);
    await p.until(PANEL);
    await p.get(`app.fire("closing")`);
    await p.until(`document.querySelector(".closing") && !${PANEL}`);
    await p.click(`document.querySelector(".closing button")`);
    await p.until(`!document.querySelector(".closing")`);
    // Also if they clicked beside the buttons in it.
    await p.size(420, 640);
    await p.click(SMILEY);
    await p.until(`document.activeElement.ariaLabel === "Find an emoji"`);
    await p.click(`document.querySelector(".emoji h3")`);
    const inside = `(() => { const r = document.querySelector(".emoji").getBoundingClientRect();
      return r.top >= 0 && r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight; })()`;
    assert.ok(await p.get(inside), "it fits in the smallest window");
    await p.get(`app.fire("closing")`);
    await p.until(`document.querySelector(".closing") && !${PANEL}`);
    await p.get("app.answer()");
  });

  page("a reply shows what it answers, and a click on that goes there", {}, async (p) => {
    const reply = (number: number) => `document.querySelector('li[data-number="${number}"] .reply')`;
    await p.until(reply(300));
    await p.get(`${reply(299)}.focus()`);
    await p.key("Enter", 13);
    const bar = `document.querySelector(".answering")`;
    await p.until(`${bar}?.innerText.includes("Replying to Sam: message 299")`);
    assert.ok(await p.get(`document.activeElement === ${BOX} && ${AT_END}`));
    await p.key("Escape", 27);
    await p.until(`!${bar}`);
    await p.write("no answer");
    await p.until("app.sent.length === 1");

    // One that is no longer loaded.
    await p.get(`(app.lines[301] = { ...app.lines[300], number: 302, answers: { number: 20, name: "Sam", text: "message 20" } }, app.fire("changed"))`);
    await p.until(last(".quote"));
    await p.click(last(".quote"));
    await p.until(on(20));
    assert.ok(await p.get(`document.querySelector('li[data-number="20"]').classList.contains("found")`));
    assert.ok(await p.get(`document.activeElement.dataset.number === "20"`), "the keyboard is there too");
    await p.click(reply(20));
    // The list leaves what they are replying to in sight.
    await p.get(PEOPLE);
    await p.type("@");
    await p.until(`${PICK}.length === 3`);
    assert.ok(await p.get(`document.querySelector(".people").getBoundingClientRect().bottom <= ${bar}.getBoundingClientRect().top`));
    await p.key("Backspace", 8);
    await p.until(`${BOX}.value === ""`);
    await p.write("an answer");
    await p.until(`app.sent[1]?.[1] === 20 && ${AT_END}`);
    await p.until(`${last(".quote")}?.innerText === "Sam message 20"`);
    assert.equal(await p.get(bar), null);
  });

  page("in a chat that is only just too long, a quote goes to the whole message", { count: 8, height: 700 }, async (p) => {
    await p.get(`app.add(1, { text: "see", answers: { number: 1, name: "Sam", text: "message 1" } })`);
    await p.until(last(".quote"));
    // Made to be 20 pixels too long.
    await p.get(`(() => { const list = ${LIST}, first = list.querySelector("li");
      for (let n = 0; list.scrollHeight - list.clientHeight < 20; n++) first.style.paddingTop = n + "px"; })()`);
    const long = `(${LIST}.scrollHeight - ${LIST}.clientHeight)`;
    assert.equal(await p.get(long), 20);
    await p.until(AT_END);
    await p.click(last(".quote"));
    await p.until(`document.querySelector('li[data-number="1"]').classList.contains("found")`);
    await p.get(`app.fire("changed")`);
    await sleep(300);
    assert.equal(await p.get(`${LIST}.scrollTop`), 0);
    // Once they scroll down, it follows again.
    await p.wheel(500);
    await p.get(`app.add(1, { text: "new" })`);
    await p.until(`${last("p")}.innerText === "new" && ${AT_END}`);
  });

  page("the keyboard gets past the messages with one Tab, and between them with the arrows", {}, async (p) => {
    const at = `document.activeElement.closest("li")?.dataset.number`;
    await p.until(AT_END);
    await p.get(`${LIST}.focus()`);
    await p.key("Tab", 9);
    await p.until(`${at} === "300"`);
    await p.key("ArrowUp", 38);
    await p.key("ArrowUp", 38);
    await p.until(`${at} === "298"`);
    await p.key("ArrowDown", 40);
    await p.until(`${at} === "299"`);
    for (let i = 0; i < 3 && !(await p.get(`document.activeElement === ${BOX}`)); i++) await p.key("Tab", 9);
    assert.ok(await p.get(`document.activeElement === ${BOX}`));
  });

  page("what is for them stands out, and a missing message is not made up", {}, async (p) => {
    await p.get(`app.add(1, { text: "@aa11 on?", for_you: true, answers: { number: null, name: "", text: "" },
      mentions: [{ code: "@aa11", name: "You", you: true }] })`);
    await p.until(last(".mention.you"));
    assert.equal(await p.get(`${last("p")}.innerText`), "@You on?");
    assert.equal(await p.get(`${last("span.quote")}.innerText`), "This answers a message that is not on this PC");
    assert.equal(await p.get(`document.querySelectorAll("li.for-you").length`), 1);
    // Someone who cannot write cannot answer either.
    await p.get(`(app.can_write = false, app.fire("changed"))`);
    await p.until(`!document.querySelector(".reply")`);
  });

  page("anyone can mute a channel, and still sees what is for them there", {}, async (p) => {
    await p.get(`app.channel("a", "plans", 3, { unread: 2, for_you: 1 })`);
    const row = `document.querySelectorAll(".channels li")[1]`;
    await p.until(row);
    const choices = `[...${row}.querySelectorAll(".menu button")].map((b) => b.textContent).join()`;
    assert.equal(await p.get(choices), "Mute", "only admins can change it");
    assert.equal(await p.get(`${row}.querySelector(".count.you").innerText`), "@");
    await p.click(`${row}.querySelector(".more")`);
    await p.until(`document.querySelector(".menu:popover-open")`);
    await p.click(`${row}.querySelector(".menu button")`);
    await p.until(`${row}.querySelector(".channel.muted .bell") && ${choices} === "Unmute"`);
    assert.equal(await p.get(`[...${row}.querySelectorAll(".count")].map((c) => c.innerText).join()`), "@,2");
    // In the smallest window, there is still room for a part of the name.
    await p.size(420, 640);
    await p.get(`(app.channels[1].name = "weekend plans and more", app.channels[1].unread = 14, app.fire("changed"))`);
    await p.until(`${row}.innerText.includes("weekend") && ${row}.innerText.includes("14")`);
    const wide = await p.get(`${row}.querySelector(".name").getBoundingClientRect().width`);
    // It was 11 once, and depends a little on the font.
    assert.ok(wide >= 25, `${wide}`);
    await p.get(`(app.fail.add("mute_channel"), ${row}.querySelector(".menu button").click())`);
    await p.until(notice("This could not be saved: the disk is full"));
    assert.ok(await p.get(`Boolean(${row}.querySelector(".bell"))`));
  });

  page("the page for the passphrase says what is wrong with the app", { asks: "passphrase", secret: "correct horse" }, async (p) => {
    await p.get(`(app.fail.add("home"), app.fire("changed"))`);
    await p.until(`${WHY}?.includes("Something went wrong")`);
  });
});
