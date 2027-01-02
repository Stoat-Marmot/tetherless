// Which square part of a picture they chose.

type Size = { width: number; height: number };

/** The middle of the part, from 0 to 1 of the picture, and how much larger it is than it has to be. */
export type Place = { x: number; y: number; zoom: number };

/** How wide the part is, in dots of the picture. */
const sideOf = ({ width, height }: Size, zoom: number) => Math.min(width, height) / zoom;

/** After dragging the picture this far over a circle that is `round` wide. It never leaves a gap. */
export function moved(size: Size, { x, y, zoom }: Place, right: number, down: number, round: number): Place {
  const side = sideOf(size, zoom);
  const along = (at: number, by: number, length: number) => {
    const edge = side / 2 / length;
    return Math.min(1 - edge, Math.max(edge, at - (by * side) / round / length));
  };
  return { x: along(x, right, size.width), y: along(y, down, size.height), zoom };
}

/** Where to draw the whole picture, so that the part fills the circle. */
export function placed(size: Size, { x, y, zoom }: Place, round: number) {
  const scale = round / sideOf(size, zoom);
  return {
    width: size.width * scale,
    height: size.height * scale,
    left: round / 2 - x * size.width * scale,
    top: round / 2 - y * size.height * scale,
  };
}

/** The part in whole dots of the picture. */
export function part(size: Size, { x, y, zoom }: Place) {
  const side = Math.max(1, Math.round(sideOf(size, zoom)));
  const start = (at: number, length: number) => Math.min(length - side, Math.max(0, Math.round(at * length - side / 2)));
  return { x: start(x, size.width), y: start(y, size.height), side };
}
