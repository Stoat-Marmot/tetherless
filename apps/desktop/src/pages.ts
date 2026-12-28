import type { Chat } from "./api";

/** Decides which part of the chat to read. What is shown always goes up to the newest message. */
export function pager(read: (from: number | null, more: boolean) => Promise<Chat>) {
  let first: number | null = null;
  let grow = false;
  let target: number | null = null;
  return {
    /** Load older messages next time. */
    older() {
      grow = true;
    },
    /** Next time, start a page before this message. */
    show(number: number) {
      target = number;
    },
    /** While `following` new messages, only the last page is needed. */
    async get(following: boolean): Promise<Chat> {
      const [growing, wanted] = [grow, target];
      const from = wanted ?? (following && !growing ? null : first);
      const chat = await read(from, growing || wanted !== null);
      // Only now, so that a failure does not forget what was asked for.
      if (growing) grow = false;
      if (target === wanted) target = null;
      first = chat.lines[0]?.number ?? null;
      return chat;
    },
  };
}
