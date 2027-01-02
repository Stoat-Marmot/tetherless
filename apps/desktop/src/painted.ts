/**
 * How much later the picture is really there, as measured on a PC. It differs, and nothing says when: with this,
 * a plain colour came first in 1 of 10 starts, for 50 ms. Without it, in most.
 */
const ARRIVES = 250;

/**
 * Calls `work` once the first text or picture of the page is on the screen. Until the page is `drawn`, all of
 * it is invisible and does not count, see `style.css`. Being asked to draw comes earlier: the browser part is
 * still starting then, and shows its last picture a while longer.
 */
export function onPainted(work: () => void) {
  let done = false;
  let arrives: ReturnType<typeof setTimeout> | undefined;
  const end = () => {
    done = true;
    clearTimeout(limit);
    clearTimeout(arrives);
    watch.disconnect();
  };
  const now = () => {
    if (done) return;
    end();
    arrives = setTimeout(work, ARRIVES);
  };
  // In case the browser part does not say.
  const limit = setTimeout(now, 400);
  const watch = new PerformanceObserver((list) => {
    if (list.getEntriesByName("first-contentful-paint").length > 0) now();
  });
  watch.observe({ type: "paint", buffered: true });
  return end;
}
