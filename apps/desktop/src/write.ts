import { PATIENCE } from "./refresh.ts";

/** What is in the box, and why the last message was not sent. */
export type Draft = { text: string; error: string };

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
  let draft: Draft = { text: "", error: "" };
  let queue: string[] = [];
  let busy = false;

  function change(to: Partial<Draft>) {
    draft = { ...draft, ...to };
    show(draft);
  }

  async function sendOne(text: string) {
    // It may still be sent, so do not offer to send it again.
    const slow = () => change({ error: `The app is not answering, so this may not be sent: ${text}` });
    const timer = setTimeout(slow, limit);
    try {
      await send(text);
    } finally {
      clearTimeout(timer);
    }
  }

  return {
    type: (text: string) => change({ text }),
    async submit() {
      if (!draft.text.trim()) return;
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
        // Put back everything that was not sent, so nothing is lost.
        const text = [...queue, draft.text].filter((part) => part).join("\n");
        queue = [];
        change({ text, error: `Not sent: ${why}.` });
      } finally {
        busy = false;
      }
    },
  };
}
