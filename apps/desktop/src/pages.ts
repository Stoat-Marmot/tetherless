import type { Chat } from "./api";

/** So many pixels from the end still counts as being there. */
export const NEAR = 40;

type Scrolled = { scrollTop: number; scrollHeight: number; clientHeight: number };

/** How far it is to the end of what is loaded. */
export const below = (at: Scrolled) => at.scrollHeight - at.scrollTop - at.clientHeight;

/**
 * Whether this is the end of the chat. If someone was at the end of what was loaded, and the rest of
 * the chat was then added below, it is if that fits on the screen, so nothing is skipped.
 */
export const atEnd = (at: Scrolled, newer: boolean, wasAtEnd = false) =>
  !newer && below(at) < (wasAtEnd ? Math.max(NEAR, at.clientHeight) : NEAR);

/**
 * Whether someone who was at the bottom, scrolled to `bottom`, has not scrolled up since. The browser
 * says so only when it next draws, so this looks where the list is now. New messages do not change
 * that, but scrolling does.
 */
export const stayed = (at: Scrolled, bottom: number) => below(at) < NEAR || at.scrollTop > bottom - NEAR;

/** They may scroll on while it is loading, but not for ever. */
const TRIES = 5;

/**
 * Decides which part of the chat to read, so that the window never holds all of it.
 *
 * `reading` is the message at the top of the screen, or null while following new messages.
 */
export function pager(read: (around: number | null) => Promise<Chat>, reading: () => number | null) {
  let target: { number: number } | null = null;
  /** What each answer was for. */
  const answers = new WeakMap<Chat, { number: number }>();
  return {
    /** Read the messages around this one, until they have been shown. */
    show(number: number) {
      target = { number };
    },
    /** They want to be somewhere else now. */
    forget() {
      target = null;
    },
    /** This is what the window shows now. Only that counts: an answer can also come too late. */
    shown(chat: Chat) {
      if (target && answers.get(chat) === target) target = null;
    },
    async get(): Promise<Chat> {
      for (let left = TRIES; ; left--) {
        const wanted = target;
        const around = wanted ? wanted.number : reading();
        const chat = await read(around);
        if (wanted) answers.set(chat, wanted);
        // If something else was asked for meanwhile, that comes next.
        if (wanted && target === wanted) return chat;
        const now = target ? target.number : reading();
        // Otherwise what they are looking at would disappear.
        const fits = now === null ? around === null : target === null && chat.lines.some((l) => l.number === now);
        if (fits || left <= 1) return chat;
      }
    },
  };
}
