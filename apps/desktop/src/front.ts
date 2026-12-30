// Whether they are using this window.
import { inTime } from "./refresh.ts";

/** How often to ask, in milliseconds. It has to be well under the time that a message takes to be read. */
const EVERY = 1000;
/** How long an answer may take. */
const LIMIT = 3000;

/**
 * Asks the app whether they are using the window, and tells `tell` at first and each time that changes. The
 * page cannot know: it can have the keyboard behind another window, and then hears nothing when they leave.
 */
export function front(ask: () => Promise<boolean>, tell: (is: boolean) => void) {
  let is: boolean | undefined;
  let asked = 0;
  let waiting = false;
  function answer(now: boolean) {
    if (now === is) return;
    is = now;
    tell(is);
  }
  async function look() {
    const mine = ++asked;
    waiting = true;
    // If this fails or takes too long, they are told about messages that they can already see.
    const now = await inTime(ask(), LIMIT).catch(() => false);
    // Something happened since, so the answer may be old.
    if (mine !== asked) return;
    waiting = false;
    answer(now);
  }
  const again = () => void look();
  /** What comes before the answer would otherwise count as seen. */
  function left() {
    answer(false);
    again();
  }
  again();
  // Not while an answer is on its way, or a slow PC would never get one.
  const tick = setInterval(() => waiting || again(), EVERY);
  addEventListener("focus", again);
  addEventListener("blur", left);
  return {
    look: again,
    /** The window is gone, whatever an answer that is on its way says. */
    gone() {
      asked += 1;
      waiting = false;
      answer(false);
    },
    stop() {
      asked += 1;
      clearInterval(tick);
      removeEventListener("focus", again);
      removeEventListener("blur", left);
    },
  };
}
