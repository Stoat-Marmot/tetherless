import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { join, parse } from "node:path";
import { test } from "node:test";

test("no two files have names that Windows cannot tell apart", () => {
  // An import leaves out the ending, so `Write.tsx` and `write.ts` are the same one there.
  const names = readdirSync(join(import.meta.dirname, "../src")).filter((name) => /\.tsx?$/.test(name));
  const same = names.map((name) => parse(name).name.toLowerCase()).filter((name, i, all) => all.indexOf(name) !== i);
  assert.deepEqual(same, []);
});
