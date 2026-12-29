import type { Chat, Home } from "./api";

/** How long the app may take to answer before we say so. */
export const PATIENCE = 20_000;

/**
 * Runs `work` one at a time, so an older answer can never replace a newer one. If it is asked for
 * while running, it runs once more afterwards, however often it was asked for.
 */
export function oneAtATime(work: (everything: boolean) => Promise<void>) {
  let running = false;
  let next: boolean | undefined;
  return async (everything: boolean) => {
    next = next || everything;
    if (running) return;
    running = true;
    try {
      while (next !== undefined) {
        const now = next;
        next = undefined;
        await work(now);
      }
    } finally {
      running = false;
    }
  };
}

/** Gives up waiting after a while. Whatever is answered later is ignored. */
export async function inTime<T>(work: Promise<T>, limit: number): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject("the app is not answering"), limit);
  });
  try {
    return await Promise.race([work, late]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Reads everything when the app says that something changed. While we cannot hear that, it reads
 * everything at each `tick` instead, and keeps trying to listen.
 */
export function watcher(
  listen: () => Promise<() => void>,
  load: (everything: boolean) => void,
  deaf: (is: boolean) => void,
) {
  let end: (() => void) | undefined;
  let [trying, stopped] = [false, false];
  let ticks = 0;
  async function start() {
    if (trying || end) return;
    trying = true;
    try {
      const heard = await listen();
      if (stopped) return heard();
      end = heard;
      deaf(false);
      // It may have changed before we were listening.
      load(true);
    } catch {
      deaf(true);
    } finally {
      trying = false;
    }
  }
  load(true);
  void start();
  return {
    /** Call this every few seconds. Connections, for example, are not announced. */
    tick() {
      ticks += 1;
      // It may also never answer.
      if (!end && ticks > 1) deaf(true);
      load(!end);
      void start();
    },
    stop() {
      stopped = true;
      end?.();
    },
  };
}

type Window = {
  getHome: () => Promise<Home>;
  getMessages: () => Promise<Chat>;
  showHome: (home: Home) => void;
  showChat: (chat: Chat) => void;
  /** Empty once everything is shown. */
  showProblem: (text: string) => void;
};

/** Keeps the window up to date. Reads the messages too if asked for everything. */
export function refresher(window: Window, limit = PATIENCE) {
  // Stays true until they are shown, so one failure cannot hide a new message.
  let readMessages = false;
  let waiting = false;
  return oneAtATime(async (everything) => {
    readMessages ||= everything || waiting;
    try {
      window.showHome(await inTime(window.getHome(), limit));
      if (readMessages) {
        const chat = await inTime(window.getMessages(), limit);
        window.showChat(chat);
        waiting = chat.lines.some((line) => line.state === "waiting");
        readMessages = false;
      }
      window.showProblem("");
    } catch (why) {
      window.showProblem(`Something went wrong: ${why}. It keeps trying.`);
    }
  });
}
