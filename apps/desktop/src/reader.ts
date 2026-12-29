import type { Chat, Line, News } from "./api";
import { inTime, PATIENCE } from "./refresh.ts";

type Shown = Pick<Chat, "read" | "news" | "newer"> & { lines: Pick<Line, "number" | "you" | "late">[] };

/** How long a message has to be on the screen before it counts as seen, in milliseconds. */
export const SEEN_AFTER = 2000;

/**
 * Knows what the person has read, and where the line that says "New" goes.
 *
 * Nothing here goes by the time in a message, since a wrong clock could then move the chat. A message
 * has been read once it was on the screen for a while at the end of the chat, in the window they are
 * using, or once they go to the end themselves.
 *
 * `now` must not change with the PC's clock.
 */
export function reader(now = () => performance.now()) {
  /** Whether they are using this window. */
  let here = false;
  /** They came to it, and what is on the screen is still from before that. */
  let coming = true;
  /** They have read every message up to this number, even if that is not saved yet. */
  let read = 0;
  /** They asked to go to the end, when this was the last message to come. */
  let goal: number | null = null;
  let line: number | null = null;
  let shown: Shown | null = null;
  /** The new messages on the screen, and since when. */
  const since = new Map<number, number>();
  /** Messages after `read` that they have seen. */
  const seen = new Set<number>();

  const upTo = () => Math.max(read, goal ?? 0);
  const news = (chat: Shown): News | null => (chat.news && chat.news.last > read ? chat.news : null);
  const isNew = (chat: Shown, line: Shown["lines"][number]) =>
    line.number > Math.max(read, chat.read) && !line.you && !line.late;

  /** The first message in the chat that they have not seen, even if it is not loaded. */
  function first(chat: Shown): number | null {
    const fresh = news(chat);
    if (!fresh) return null;
    const waits = (number: number) => number > upTo() && !seen.has(number);
    if (waits(fresh.first)) return fresh.first;
    return chat.lines.find((l) => isNew(chat, l) && waits(l.number))?.number ?? null;
  }

  function note() {
    for (const [number, start] of since) if (now() - start >= SEEN_AFTER) seen.add(number);
  }

  /** The last new message there is, as far as they can know. */
  const last = () => shown?.news?.last ?? null;

  return {
    /** The message that the line goes above. */
    line: () => line,
    /** What they have read, to save it, and to tell the app when asking for messages. */
    read: () => read,
    isNew,

    /** They came to the window, or went to another. */
    here(is: boolean) {
      if (is && !here) {
        coming = true;
        // `look` puts it back if anything is new.
        line = null;
      }
      if (!is) since.clear();
      here = is;
    },

    /** They moved in the chat by themselves, or asked for another part of it. */
    moved() {
      goal = null;
    },

    /** They asked to go to the end. What is there now counts as read, once the end has loaded. */
    goToEnd() {
      goal = last();
    },
    last,

    /**
     * Their message was sent, which goes to the end. That can take a while, so only what there was
     * when they pressed Enter counts as read: `known`, from `last`.
     */
    sent(known: number | null) {
      line = null;
      goal = Math.max(goal ?? 0, known ?? 0) || null;
    },

    /**
     * The chat was read again. `following` is whether they were at its end. Returns the first message
     * they have not seen, which must not go off the top of the screen by itself.
     */
    look(chat: Shown, following: boolean): number | null {
      note();
      const start = first(chat);
      const follows = here && !coming && following;
      if (start !== null && !follows && (line === null || !here || coming || line <= read)) line = start;
      return here && following ? start : null;
    },

    /** Not all that is new fits on the screen, so the chat stops at this message. */
    stop(at: number) {
      line = at;
    },

    /** `look` was given this, and now it is on the screen. */
    shown(chat: Shown) {
      shown = chat;
      if (here) coming = false;
      read = Math.max(read, chat.read);
      if (goal !== null && !chat.newer) {
        read = Math.max(read, goal);
        goal = null;
      }
    },

    /** The first message in what is shown that they have not seen. */
    first: () => (here && !coming && shown ? first(shown) : null),

    /** They scrolled to the end themselves. */
    reachedEnd() {
      if (here && !coming && shown && !shown.newer) read = Math.max(read, shown.news?.last ?? 0);
    },

    /**
     * The end of the chat is on the screen, with these of the new messages. Returns whether to say so
     * again later, since some have not been there long enough.
     */
    onScreen(numbers: number[]): boolean {
      note();
      for (const number of since.keys()) if (!numbers.includes(number)) since.delete(number);
      if (!here || coming || !shown || shown.newer) {
        since.clear();
        return false;
      }
      for (const number of numbers) if (!since.has(number)) since.set(number, now());
      const chat = shown;
      const fresh = news(chat);
      if (!fresh) return false;
      const lines = chat.lines.filter((l) => isNew(chat, l));
      // Otherwise some may come before what is loaded, and nobody has seen those.
      if (lines.some((l) => l.number === fresh.first)) {
        const unseen = lines.map((l) => l.number).filter((number) => !seen.has(number));
        read = Math.max(read, unseen.length ? Math.min(...unseen) - 1 : fresh.last);
        for (const number of seen) if (number <= read) seen.delete(number);
      }
      return numbers.some((number) => number > read && !seen.has(number));
    },

    /** How many are new after what is loaded. */
    below: (chat: Shown) => news(chat)?.below ?? 0,
  };
}

/**
 * Saves what they have read. If that fails or is never answered, `retry` tries again. `tell` gets the
 * reason, or nothing.
 */
export function saver(save: (last: number) => Promise<void>, tell: (why: string) => void, limit = PATIENCE) {
  let [wanted, saved] = [0, 0];
  let busy = false;
  async function retry() {
    if (busy) return;
    busy = true;
    try {
      while (wanted > saved) {
        const last = wanted;
        await inTime(save(last), limit);
        saved = last;
        tell("");
      }
    } catch (why) {
      tell(String(why));
    } finally {
      busy = false;
    }
  }
  return {
    want(last: number) {
      if (last <= wanted) return;
      wanted = last;
      void retry();
    },
    /** The most that was asked for, saved or not. */
    wanted: () => wanted,
    retry: () => void retry(),
  };
}
