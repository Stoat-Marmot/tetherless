import assert from "node:assert/strict";
import { test } from "node:test";
import type { Home, Person } from "../src/api.ts";
import { alreadyIn, arrivals, isOver, wasDeleted, withNames } from "../src/arrivals.ts";
import { until } from "../src/words.ts";

const person = (id: string, invited_by: string | null = null) => ({ id, name: id, you: id === "me", invited_by }) as Person;
const home = (group: Home["group"], ...people: Person[]) => ({ group, people, can_write: group === "in" }) as Home;
const [me, sam, ann] = [person("me"), person("sam", "You"), person("ann", "sam")];

test("what was so when the window opened is not news", () => {
  const news = arrivals();
  assert.deepEqual(news(home("unknown")), []);
  assert.deepEqual(news(home("in", me, sam)), []);
  assert.deepEqual(news(home("in", me, sam)), []);
});

test("it says who joined and who invited them", () => {
  const news = arrivals();
  news(home("in", me));
  const told = news(home("in", me, sam, ann, person("bo")));
  assert.deepEqual(told, ["sam joined. You invited them.", "ann joined. sam invited them.", "bo joined."]);
  assert.deepEqual(news(home("in", me, sam)), [], "nobody joined");
  assert.deepEqual(news(home("unknown")), []);
  assert.deepEqual(news(home("in", me, sam)), []);
});

test("someone a split left out for a moment did not join again", () => {
  const news = arrivals();
  news(home("in", me, sam));
  assert.deepEqual(news(home("in", me)), []);
  assert.deepEqual(news(home("in", me, person("sam"))), []);
  assert.deepEqual(news(home("in", me)), []);
  assert.deepEqual(news(home("in", me, sam)), ["sam joined. You invited them."], "invited back");
});

test("it says what happened to us, and not that everyone else joined", () => {
  const news = arrivals();
  news(home("none"));
  assert.match(news(home("in", me))[0]!, /group is ready/);
  const joined = arrivals();
  joined(home("none"));
  const told = joined(home("in", me, sam, ann));
  assert.equal(told.length, 1);
  assert.match(told[0]!, /from now on/);
  assert.deepEqual(joined(home("removed", sam, ann)), []);
  assert.match(joined(home("in", me, sam, ann))[0]!, /back in the group/);
});

test("someone who changed their mind is back once they can write", () => {
  const news = arrivals();
  news(home("left"));
  const waits = { ...home("in", me, sam), can_write: false };
  assert.deepEqual(news(waits), []);
  assert.deepEqual(news(waits), []);
  assert.match(news(home("in", me, sam))[0]!, /back in the group/);
  assert.deepEqual(news(waits), []);
  assert.deepEqual(news(home("in", me, sam)), [], "only the first time");
});

test("earlier notes go once they are no longer true", () => {
  const now = { ...home("in", me), channels: [{ id: "a", name: "games", unread: 0 }] } as Home;
  const joined = arrivals();
  joined(home("none"));
  const first = joined(home("in", me, sam))[0]!;
  joined(home("removed", sam));
  const back = joined(home("in", me, sam));
  assert.ok(isOver(first, back, now) && !isOver(first, [], now));
  const again = alreadyIn([first, ...back, "sam joined."]);
  assert.equal(again.length, 2, "only one of them says that they are in");
  assert.deepEqual(alreadyIn(again), again);
  assert.ok(isOver(again[1]!, [first], now) && isOver(again[1]!, back, now));
  assert.ok(isOver(wasDeleted("games", true), [], now) && !isOver(wasDeleted("plans", true), [], now));
});

test("an invite says on which day it ends", () => {
  const at = (days: number) => {
    const date = new Date();
    date.setHours(12, 0, 0, 0);
    date.setDate(date.getDate() + days);
    return until(date.getTime() / 1000);
  };
  assert.match(at(0), /today$/);
  assert.match(at(1), /tomorrow$/);
  assert.doesNotMatch(at(3), /today|tomorrow/);
});

test("a note gets their name once it is known", () => {
  const known = { ...home("in", me), people: [{ ...sam, name: "Sam", unclear: false }, { ...ann, name: "Ann", unclear: true }] } as Home;
  assert.equal(withNames("sam joined. ann invited them.", known), "Sam joined. Ann (ann) invited them.");
  for (const note of ["Sam joined. You invited them.", "# sam joined. was deleted.", "sam"]) {
    assert.equal(withNames(note, known), note);
    assert.equal(withNames(withNames(note, known), known), note);
  }
});
