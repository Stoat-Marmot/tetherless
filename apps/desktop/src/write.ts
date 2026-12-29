import { PATIENCE } from "./refresh.ts";

/** What is in the box, why the last message was not sent, and how many are still being sent. */
export type Draft = { text: string; error: string; waiting: number };

/** Whether closing now would lose something they sent. */
export const isUnsent = (draft: Draft) => draft.waiting > 0 || (draft.error !== "" && draft.text.trim() !== "");

/**
 * Sends messages in the order they were written. It lives outside the box, so a draft is still there
 * if the box goes away for a while.
 */
export function writer(
  send: (text: string) => Promise<void>,
  show: (draft: Draft) => void,
  sent: () => void,
  limit = PATIENCE,
) {
  let draft: Draft = { text: "", error: "", waiting: 0 };
  const queue: string[] = [];
  let busy = false;
  let stuck = false;

  function change(to: Partial<Draft>) {
    draft = { ...draft, ...to, waiting: queue.length };
    show(draft);
  }

  /** Takes back what was not handed to the app yet, so nothing waits where nobody can see it. */
  function takeBack(from: number) {
    const text = [...queue.splice(from), draft.text].filter((part) => part).join("\n");
    return { text };
  }

  async function sendOne(text: string) {
    const timer = setTimeout(() => {
      stuck = true;
      // This one may still be sent, so do not offer to send it again.
      change({ ...takeBack(1), error: `The app is not answering, so this may not be sent: ${text}` });
    }, limit);
    try {
      await send(text);
    } finally {
      clearTimeout(timer);
      stuck = false;
    }
  }

  return {
    type: (text: string) => change({ text }),
    async submit() {
      // While it does not answer, what they write stays in the box.
      if (stuck || !draft.text.trim()) return;
      queue.push(draft.text);
      // Now, not once it is sent, or it would take what they type meanwhile with it.
      change({ text: "" });
      if (busy) return;
      busy = true;
      try {
        for (let text = queue[0]; text !== undefined; text = queue[0]) {
          await sendOne(text);
          queue.shift();
          change({ error: "" });
          sent();
        }
      } catch (why) {
        change({ ...takeBack(0), error: `Not sent: ${why}.` });
      } finally {
        busy = false;
      }
    },
  };
}
