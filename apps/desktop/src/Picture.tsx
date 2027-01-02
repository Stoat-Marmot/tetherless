// People's pictures, and choosing your own.
import { createContext, type PointerEvent, useContext, useEffect, useRef, useState } from "react";
import { getPicture, type Left, openPicture, type Person, removeMyPicture, setMyPicture } from "./api";
import { Ask } from "./Ask";
import { part, type Place, placed, moved } from "./part";

/** Who has a picture. See `Person`. */
export const Pictured = createContext<ReadonlyMap<string, string>>(new Map());

export const pictured = (people: (Person | Left)[]) =>
  new Map(people.flatMap(({ id, picture }) => (picture === null ? [] : [[id, picture] as const])));

const forget = (url: Promise<string | null>) => void url.then((url) => url && URL.revokeObjectURL(url), () => {});

/** The latest picture we loaded of each person. It stays, since they can be on the screen many times. */
const loaded = new Map<string, { picture: string; url: Promise<string | null> }>();
/** How long to wait before a picture that did not load is tried again. */
const WAIT = 1000;
const LONGEST_WAIT = 5 * 60 * 1000;

function load(id: string, picture: string) {
  const known = loaded.get(id);
  if (known?.picture === picture) return known.url;
  // What still shows the older one has drawn it already.
  if (known) forget(known.url);
  const url = getPicture(id).then((image) => (image.byteLength ? asUrl(image) : null));
  url.catch(() => loaded.get(id)?.url === url && loaded.delete(id));
  loaded.set(id, { picture, url });
  return url;
}

/** The group was deleted. */
export function forgetPictures() {
  for (const { url } of loaded.values()) forget(url);
  loaded.clear();
}

const asUrl = (image: ArrayBuffer) => URL.createObjectURL(new Blob([image], { type: "image/jpeg" }));

/** Someone's picture, or the first letter of their name. */
export function Picture({ id, name, small }: { id?: string; name: string; small?: boolean }) {
  const picture = useContext(Pictured).get(id ?? "");
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let over = false;
    let timer: ReturnType<typeof setTimeout>;
    function show(id: string, picture: string, wait: number) {
      load(id, picture).then(
        (url) => over || setUrl(url),
        () => {
          if (over) return;
          setUrl(null);
          timer = setTimeout(() => show(id, picture, Math.min(wait * 2, LONGEST_WAIT)), wait);
        },
      );
    }
    if (id === undefined || picture === undefined) setUrl(null);
    else show(id, picture, WAIT);
    return () => {
      over = true;
      clearTimeout(timer);
    };
  }, [id, picture]);
  return (
    <span className={small ? "picture small" : "picture"} aria-hidden="true">
      {url ? <img src={url} alt="" draggable={false} onError={() => setUrl(null)} /> : [...name][0]?.toUpperCase()}
    </span>
  );
}

const MOST = 25 * 1024 * 1024;

type Chosen = { bytes: Uint8Array; url: string };

/** In the settings. */
export function PictureSetting({ me }: { me?: Person }) {
  const input = useRef<HTMLInputElement>(null);
  const choose = useRef<HTMLButtonElement>(null);
  const removed = useRef(false);
  const [chosen, setChosen] = useState<Chosen>();
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => () => void (chosen && URL.revokeObjectURL(chosen.url)), [chosen]);

  async function open(file: File) {
    setError("");
    if (file.size > MOST) return setError("This file is too large. A picture can be up to 25 MB.");
    setBusy(true);
    try {
      const preview = await openPicture(new Uint8Array(await file.arrayBuffer()));
      setChosen({ bytes: new Uint8Array(preview), url: asUrl(preview) });
    } catch (why) {
      setError(`${why}`);
    }
    setBusy(false);
  }

  return (
    <fieldset>
      <legend>Your picture</legend>
      <div className="line">
        <div className="mine">
          <Picture id={me?.id} name={me?.chosen ?? "You"} />
          <p role="status">{busy ? "Opening the picture…" : me?.picture ? "Everyone in your group sees it." : "Your friends see a letter."}</p>
        </div>
        <div className="row">
          {/* Not turned off while a file opens, which would leave the keyboard nowhere. */}
          <button ref={choose} className="plain" onClick={() => busy || input.current?.click()}>
            {me?.picture ? "Change picture" : "Choose picture"}
          </button>
          {me?.picture && (
            <button className="plain" onClick={() => busy || setRemoving(true)}>
              Remove picture
            </button>
          )}
        </div>
      </div>
      <p className="error" role="alert">
        {error}
      </p>
      <input
        ref={input}
        type="file"
        hidden
        accept=".jpg,.jpeg,.png,.webp"
        onChange={(event) => {
          const file = event.target.files?.[0];
          // Or choosing the same file again would do nothing.
          event.target.value = "";
          if (file) void open(file);
        }}
      />
      {chosen && <PartPopup chosen={chosen} done={() => setChosen(undefined)} />}
      {removing && (
        <Ask
          title="Remove your picture?"
          yes="Yes, remove it"
          go={async () => {
            await removeMyPicture();
            removed.current = true;
          }}
          done={() => {
            setRemoving(false);
            // The button that had the keyboard goes away with the picture.
            if (removed.current) choose.current?.focus();
            removed.current = false;
          }}
        >
          <p>Your friends see the first letter of your name again.</p>
        </Ask>
      )}
    </fieldset>
  );
}

/** How wide the circle is that they choose the part in. */
const ROUND = 240;
const STEP = 8;
const percent = (part: number) => `${Math.round(part * 100)}%`;

function PartPopup({ chosen, done }: { chosen: Chosen; done: () => void }) {
  const [size, setSize] = useState<{ width: number; height: number }>();
  const [place, setPlace] = useState<Place>({ x: 0.5, y: 0.5, zoom: 1 });
  const from = useRef<{ x: number; y: number }>(undefined);
  const shown = size && placed(size, place, ROUND);
  const move = (x: number, y: number) => size && setPlace((now) => moved(size, now, x, y, ROUND));

  function drag(event: PointerEvent) {
    if (!from.current) return;
    move(event.clientX - from.current.x, event.clientY - from.current.y);
    from.current = { x: event.clientX, y: event.clientY };
  }

  return (
    <Ask
      title="Choose the part to show"
      yes="Save"
      ready={!!size}
      go={async () => {
        const { x, y, side } = part(size!, place);
        await setMyPicture(chosen.bytes, x, y, side);
      }}
      done={done}
    >
      <p>Drag the picture to move it. Everyone in your group will see it.</p>
      <div
        className="part"
        // A screen reader would otherwise keep the arrow keys for itself.
        role="application"
        tabIndex={0}
        aria-label="The part to show. The arrow keys move the picture."
        aria-describedby="part-place"
        onPointerDown={(event) => {
          event.currentTarget.setPointerCapture(event.pointerId);
          from.current = { x: event.clientX, y: event.clientY };
        }}
        onPointerMove={drag}
        onPointerUp={() => (from.current = undefined)}
        onPointerCancel={() => (from.current = undefined)}
        onKeyDown={(event) => {
          const by = { ArrowLeft: [-STEP, 0], ArrowRight: [STEP, 0], ArrowUp: [0, -STEP], ArrowDown: [0, STEP] }[event.key];
          if (!by) return;
          event.preventDefault();
          move(by[0]!, by[1]!);
        }}
      >
        <img
          src={chosen.url}
          alt=""
          draggable={false}
          style={shown}
          onLoad={(event) => setSize({ width: event.currentTarget.naturalWidth, height: event.currentTarget.naturalHeight })}
        />
      </div>
      <p id="part-place" className="spoken" role="status">
        {`The middle of the circle is ${percent(place.x)} from the left and ${percent(place.y)} from the top.`}
      </p>
      <label className="zoom">
        Zoom
        <input
          type="range"
          min={1}
          max={4}
          step={0.05}
          value={place.zoom}
          aria-valuetext={`${percent(place.zoom)} of the smallest size`}
          onChange={(event) => {
            const zoom = Number(event.target.value);
            if (size) setPlace((now) => moved(size, { ...now, zoom }, 0, 0, ROUND));
          }}
        />
      </label>
    </Ask>
  );
}
