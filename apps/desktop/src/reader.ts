import type { Chat, Line, News } from "./api";

type Read = Pick<Chat, "read" | "news" | "newer">;

/**
 * Decides where the line that says "New" goes: above the first message that came since the person last
 * had the end of the chat on the screen, in the window they were using. It never moves the chat
 * itself, and says when to go to the line.
 *
 * `now` is in seconds since 1970.
 */
export function reader(now = () => Date.now() / 1000) {
  /** Whether they are using this window, and since when. */
  let here = false;
  let came = 0;
  /** Since then, they have scrolled, sent something or gone to the end, so the chat may follow. */
  let settled = false;
  /** What is on the screen is from before they came, or is about to be replaced by the line. */
  let old = true;
  /** What they have read, even if that is not saved yet. */
  let read = 0;
  let line: number | null = null;

  const news = (chat: Read): News | null => (chat.news && chat.news.last > read ? chat.news : null);

  return {
    /** The message that the line goes above. */
    line: () => line,

    /** They came to the window, or went to another. */
    here(is: boolean) {
      if (is && !here) {
        came = now();
        settled = false;
        old = true;
        // `look` puts it back if anything is new.
        line = null;
      }
      here = is;
    },

    /** They moved in the chat by themselves. */
    moved() {
      settled = true;
    },

    sent() {
      settled = true;
      line = null;
    },

    /**
     * Something may have come. `following` is whether they were at the end before it did. Returns
     * whether to go to the line, instead of to the end.
     */
    look(chat: Read, following: boolean): boolean {
      old = true;
      const fresh = news(chat);
      if (!fresh) return false;
      if (!here) {
        line = fresh.first;
        return false;
      }
      if (following) {
        // What was written before they came is what they missed, even if it only gets here now. It
        // comes in parts, so the line stays above the first of them.
        const missed = fresh.sent < came || fresh.arrived < came;
        if (settled || !missed) return false;
        line ??= fresh.first;
        return true;
      }
      if (line === null || (settled && line <= read)) line = fresh.first;
      return false;
    },

    /** What `look` was given is on the screen now, at the line if it said so. */
    shown() {
      old = false;
    },

    /**
     * The end of what is loaded is on the screen. If that is the end of the chat, returns up to where
     * it was new to them, to save it.
     */
    atEnd(chat: Read): number | null {
      const fresh = here && !old && !chat.newer ? news(chat) : null;
      if (!fresh) return null;
      read = fresh.last;
      return read;
    },

    isNew: (chat: Read, line: Pick<Line, "number" | "you" | "late">) =>
      line.number > Math.max(read, chat.read) && !line.you && !line.late,

    /** How many are new after what is loaded. */
    below: (chat: Read) => news(chat)?.below ?? 0,
  };
}
