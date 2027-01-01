import { moved, type Chosen, withCodes } from "./mentions.ts";
import { PATIENCE } from "./refresh.ts";

/** A message that they are answering. */
export type Answers = { number: number; name: string; text: string };

/** What they wrote, whom they picked in it, and what it answers. */
export type Part = { text: string; picks?: Chosen[]; answers?: Answers };

/** What is in the box, why the last message was not sent, and how many are still being sent. */
export type Draft = Part & { error: string; waiting: number };

/** Whether closing now would lose something they sent. */
export const isUnsent = (draft: Draft) => draft.waiting > 0 || (draft.error !== "" && draft.text.trim() !== "");

/** Several messages as one. It only answers something if they all answer that, or the rest would seem to. */
function together(parts: Part[]): Part {
  parts = parts.filter((part) => part.text || part.answers);
  let text = "";
  const picks: Chosen[] = [];
  for (const part of parts.filter((part) => part.text)) {
    if (text) text += "\n";
    const from = text.length;
    picks.push(...(part.picks ?? []).map((pick) => ({ ...pick, at: from + pick.at })));
    text += part.text;
  }
  const answers = parts[0]?.answers;
  return { text, picks, answers: parts.every((part) => part.answers?.number === answers?.number) ? answers : undefined };
}

/**
 * Sends messages in the order they were written. It lives outside the box, so a draft is still there
 * if the box goes away for a while.
 */
export function writer(
  send: (text: string, answers: number | null) => Promise<void>,
  show: (draft: Draft) => void,
  sent: (known: number | null) => void,
  limit = PATIENCE,
) {
  let draft: Draft = { text: "", error: "", waiting: 0 };
  const queue: (Part & { known: number | null })[] = [];
  let busy = false;
  let stuck = false;

  function change(to: Partial<Draft>) {
    draft = { ...draft, ...to, waiting: queue.length };
    if (!draft.answers) delete draft.answers;
    if (!draft.picks?.length) delete draft.picks;
    show(draft);
  }

  /** Takes back what was not handed to the app yet, so nothing waits where nobody can see it. */
  function takeBack(from: number) {
    return together([...queue.splice(from), draft]);
  }

  async function sendOne({ text, picks, answers }: Part) {
    const timer = setTimeout(() => {
      stuck = true;
      // This one may still be sent, so do not offer to send it again.
      change({ ...takeBack(1), error: `The app is not answering, so this may not be sent: ${text}` });
    }, limit);
    try {
      await send(withCodes(text, picks), answers?.number ?? null);
    } finally {
      clearTimeout(timer);
      stuck = false;
    }
  }

  return {
    /** `caret` is where it is now, and `pick` someone they just chose. */
    type: (text: string, caret?: number, pick?: Chosen) =>
      change({ text, picks: [...moved(draft.picks ?? [], draft.text, text, caret), ...(pick ? [pick] : [])] }),
    /** The next message answers this one. */
    answer: (answers?: Answers) => change({ answers }),
    /** Takes out what could not be sent, if there is nowhere to show it here any more. */
    take(): Part | undefined {
      if (busy || !isUnsent(draft)) return undefined;
      const { text, picks } = draft;
      change({ text: "", error: "", picks: undefined, answers: undefined });
      return { text, picks };
    },
    /** Puts that in front of what is in the box, and says why. */
    give: (part: Part, error: string) => change({ ...together([part, draft]), error }),
    /** `known` is the last message there was when they pressed Enter. `sent` gets it back. */
    async submit(known: number | null = null) {
      // While it does not answer, what they write stays in the box.
      if (stuck || !draft.text.trim()) return;
      queue.push({ text: draft.text, picks: draft.picks, answers: draft.answers, known });
      // Now, not once it is sent, or it would take what they type meanwhile with it.
      change({ text: "", picks: undefined, answers: undefined });
      if (busy) return;
      busy = true;
      try {
        for (let next = queue[0]; next; next = queue[0]) {
          await sendOne(next);
          queue.shift();
          change({ error: "" });
          sent(next.known);
        }
      } catch (why) {
        change({ ...takeBack(0), error: `Not sent: ${why}.` });
      } finally {
        busy = false;
      }
    },
  };
}
