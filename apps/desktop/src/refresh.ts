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
