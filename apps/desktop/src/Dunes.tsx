import type { Look } from "./api";

// Our own drawing. Its colours are in style.css, one set for light and one for dark.
function wave(y: number, height: number, width: number, shift: number) {
  let path = "M-10 490";
  for (let x = -10; x <= 690; x += 10) {
    const at =
      y + height * Math.sin(x / width + shift) + height * 0.45 * Math.sin(x / (width * 0.43) + shift * 2);
    path += `L${x} ${at.toFixed(1)}`;
  }
  return path + "L690 490Z";
}

const sky = Array.from({ length: 7 }, (_, i) => wave(50 + i * 34, 13, 95 + i * 6, i * 0.7 + 0.4));
const sand = [
  wave(290, 24, 130, 1),
  wave(325, 26, 110, 2.6),
  wave(362, 20, 140, 4.1),
  wave(395, 22, 100, 0.3),
  wave(435, 16, 120, 2),
];

/** What is behind the chat. Nothing until it is known, since the window already has the colour of the sky. */
export function Backdrop({ look }: { look: Look | null }) {
  if (!look) return null;
  return look.background === "plain" ? <div className="background plain" /> : <Dunes dim={look.dim} />;
}

function Dunes({ dim }: { dim: number }) {
  return (
    <svg className="background" viewBox="0 0 680 480" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
      <rect width="680" height="480" fill="var(--sky-0)" />
      <g stroke="var(--outline)" strokeWidth="2.5">
        {sky.map((d, i) => (
          <path key={i} d={d} fill={`var(--sky-${i + 1})`} />
        ))}
        <circle cx="500" cy="118" r="54" fill="var(--sun)" />
        {sand.map((d, i) => (
          <path key={i} d={d} fill={`var(--sand-${i + 1})`} />
        ))}
      </g>
      {dim > 0 && <rect className="dim" width="680" height="480" fill="#000" opacity={dim / 100} />}
    </svg>
  );
}
