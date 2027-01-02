import assert from "node:assert/strict";
import { test } from "node:test";
import { moved, part, placed } from "../src/part.ts";

const WIDE = { width: 1000, height: 400 };
const MIDDLE = { x: 0.5, y: 0.5, zoom: 1 };

test("at first it is the middle of the picture, as large as it can be", () => {
  assert.deepEqual(part(WIDE, MIDDLE), { x: 300, y: 0, side: 400 });
  assert.deepEqual(placed(WIDE, MIDDLE, 200), { width: 500, height: 200, left: -150, top: 0 });
});

test("dragging to the right shows more of the left, and stops at the edge", () => {
  const some = moved(WIDE, MIDDLE, 50, 50, 200);
  assert.deepEqual(part(WIDE, some), { x: 200, y: 0, side: 400 });
  assert.deepEqual(part(WIDE, moved(WIDE, some, 9999, 0, 200)), { x: 0, y: 0, side: 400 });
  assert.deepEqual(part(WIDE, moved(WIDE, some, -9999, 0, 200)), { x: 600, y: 0, side: 400 });
});

test("zooming out at an edge leaves no gap", () => {
  const near = moved(WIDE, { ...MIDDLE, zoom: 4 }, -9999, -9999, 200);
  assert.deepEqual(part(WIDE, near), { x: 900, y: 300, side: 100 });
  assert.deepEqual(part(WIDE, moved(WIDE, { ...near, zoom: 1 }, 0, 0, 200)), { x: 600, y: 0, side: 400 });
});

test("the part is always inside the picture", () => {
  for (const size of [WIDE, { width: 1, height: 1 }, { width: 3, height: 7 }, { width: 1023, height: 1024 }]) {
    for (const zoom of [1, 1.35, 4]) {
      for (const by of [-9999, -3, 0, 3, 9999]) {
        const { x, y, side } = part(size, moved(size, { ...MIDDLE, zoom }, by, -by, 240));
        assert.ok(x >= 0 && y >= 0 && side >= 1 && x + side <= size.width && y + side <= size.height);
      }
    }
  }
});
