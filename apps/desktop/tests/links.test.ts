import assert from "node:assert/strict";
import { test } from "node:test";
import { links } from "../src/links.ts";

/** What can be clicked, as it is shown. */
const shown = (text: string) => links(text).flatMap((part) => (typeof part === "string" ? [] : [part.shown]));
const opens = (text: string) => links(text).flatMap((part) => (typeof part === "string" ? [] : [part.url]));

test("links are found between other words", () => {
  assert.deepEqual(links("see https://a.com/b?c=d#e and www.b.org now"), [
    "see ",
    { url: "https://a.com/b?c=d#e", shown: "https://a.com/b?c=d#e" },
    " and ",
    { url: "https://www.b.org/", shown: "www.b.org" },
    " now",
  ]);
  assert.deepEqual(shown("HTTP://A.com/B\nhttp://192.168.1.1:8080/x"), ["HTTP://A.com/B", "http://192.168.1.1:8080/x"]);
  assert.deepEqual(links("nothing here"), ["nothing here"]);
  assert.deepEqual(links(""), []);
});

test("the sentence around a link is not part of it", () => {
  for (const [text, link] of [
    ["Look: https://a.com/b.", "https://a.com/b"],
    ["(https://a.com/b)", "https://a.com/b"],
    ["(see https://a.com/b_(c)).", "https://a.com/b_(c)"],
    ["https://en.wikipedia.org/wiki/Rust_(film)", "https://en.wikipedia.org/wiki/Rust_(film)"],
    ["link:https://a.com?!...", "https://a.com"],
    ['"https://a.com/b",', "https://a.com/b"],
    ["<https://a.com/b>", "https://a.com/b"],
    ["**https://a.com/b**", "https://a.com/b"],
    ["看https://a.com/b。好", "https://a.com/b"],
    ["https://a.com👍🏽", "https://a.com"],
    ["`https://a.com/b`", "https://a.com/b"],
    ["~~https://a.com/b~~ and ||more||", "https://a.com/b"],
    ["https://a.com/Brand™/x", "https://a.com/Brand™/x"],
    ["https://fa.a.com/می\u200cخواهم", "https://fa.a.com/می\u200cخواهم"],
  ] as const) {
    assert.deepEqual(shown(text), [link], text);
  }
});

test("two links next to each other stay two", () => {
  assert.deepEqual(shown("[https://a.com/x](https://a.com/y)"), ["https://a.com/x", "https://a.com/y"]);
  assert.deepEqual(shown("https://a.com,https://b.com;www.c.org"), ["https://a.com", "https://b.com", "www.c.org"]);
  assert.deepEqual(shown("https://a.com/save/https://b.com/x,y"), ["https://a.com/save/https://b.com/x,y"]);
});

test("other things stay ordinary text", () => {
  for (const text of [
    "youtube.com notes.md",
    "file:///C:/Windows/notepad.exe",
    "file://www.a.com/x",
    "\\\\www.a.com\\share",
    "javascript:alert(1) steam://run/1 ms-settings:about mailto:me@www.a.com",
    "https:// http://. www. www.. www.com www...com",
    "xhttps://a.com",
    "https://a b",
  ]) {
    assert.deepEqual(shown(text), text.endsWith("a b") ? ["https://a"] : [], text);
  }
});

test("a link cannot look as if it goes somewhere else", () => {
  for (const text of ["https://google.com@bad.com", "https://google.com:x@bad.com/", "https://@bad.com", "www.google.com@www.bad.com"]) {
    assert.deepEqual(links(text), [text]);
  }
  // The first letter is Russian.
  assert.deepEqual(shown("https://аpple.com/x"), ["https://xn--pple-43d.com/x"]);
  assert.deepEqual(shown("www.аpple.com"), ["https://www.xn--pple-43d.com/"]);
  // Other ways to write an address.
  assert.deepEqual(shown("http://2130706433/ https://%62ad.com https:///bad.com"), ["http://127.0.0.1/", "https://bad.com/", "https://bad.com/"]);
  assert.deepEqual(shown("https://google.com\\.bad.com"), ["https://google.com/.bad.com"]);
  assert.deepEqual(shown("https://google.com／.bad.com").join(), "");
  // Characters that cannot be seen, or that turn the text around, are not in it.
  for (const hidden of ["\u202e", "\u200b", "\u2066", "\u0000", "\u00ad"]) {
    assert.deepEqual(shown(`https://bad.com/${hidden}moc`), ["https://bad.com/"]);
  }
});

test("what is shown goes to the same site as what opens", () => {
  const parts = ["https://", "http:", "//", "/", "\\", "www.", "a.com", "б.com", "@", ":", "80", ".", "?", "#", "[", "]", "%2e", "１", "。", " "];
  let seed = 1;
  const next = (to: number) => (seed = (seed * 48271) % 2147483647) % to;
  let found = 0;
  for (let i = 0; i < 20_000; i++) {
    const text = parts[next(2)]! + Array.from({ length: 1 + next(7) }, () => parts[next(parts.length)]).join("");
    for (const part of links(text)) {
      if (typeof part === "string") continue;
      found++;
      const { host } = new URL(part.url);
      const site = part.shown.replace(/^https?:\/\//i, "").split(/[/?#]/)[0];
      assert.equal(site!.toLowerCase(), host, text);
      assert.match(host, /^[\x21-\x7e]+$/);
    }
  }
  assert.ok(found > 1000, `${found}`);
});

test("one message cannot keep the window busy", () => {
  assert.equal(opens("www.a.com ".repeat(800)).length, 50);
  // Also if mentions split it into parts.
  const left = { links: 3 };
  assert.deepEqual(["www.a.com www.b.com", "www.c.com www.d.com", "www.e.com"].map((part) => links(part, left).filter((one) => typeof one !== "string").length), [2, 1, 0]);
  assert.equal(links("www.a.com ".repeat(800)).map((part) => (typeof part === "string" ? part : part.shown)).join(""), "www.a.com ".repeat(800));
});
