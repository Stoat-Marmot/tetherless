/**
 * How much later the picture is really there. It differs, and nothing says when. On a PC it was mostly up to
 * 285 ms: after 250, a plain colour still came first in half of the starts, for about 20 ms.
 */
const ARRIVES = 350;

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
