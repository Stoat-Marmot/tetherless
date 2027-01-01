import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Channel, type Deleted, deleteChannel, type Home, makeChannel, renameChannel, restoreChannel } from "./api";
import { Ask } from "./Ask";
import { Menu } from "./Menu";
import { dayAndTime, newBelow } from "./words";

/** The channel that every group has. Its name can change. */
export const FIRST = "0".repeat(32);

/** The app counts letters, which can take more than one place each. It says so if there are too many. */
const LONGEST = 64;

/** What they want to do about channels, until they say yes or no. */
export type Wanted = { what: "make" | "deleted" } | { what: "rename" | "delete"; id: string };

/** On the left. `current` is what the window shows, or nothing if that is not a channel. */
export function Channels({ home, current, unsent, open, ask, mute }: {
  home?: Home;
  current?: string;
  /** Whether something they wrote there could not be sent. */
  unsent: (id: string) => boolean;
  open: (id: string) => void;
  ask: (wanted: Wanted) => void;
  mute: (id: string, muted: boolean) => void;
}) {
  const can = !!home?.can_change_channels;
  const list = useRef<HTMLUListElement>(null);
  const there = !!home?.channels.some(({ id }) => id === current);
  // A new one is at the end, which may be out of sight.
  useEffect(() => {
    list.current?.querySelector("[aria-current]")?.scrollIntoView({ block: "nearest" });
  }, [current, there]);
  return (
    <>
      <div className="top">
        <h2>Text</h2>
        {can && (
          <button className="more" aria-label="Make a channel" title="Make a channel" onClick={() => ask({ what: "make" })}>
            <span aria-hidden="true">+</span>
          </button>
        )}
      </div>
      <ul ref={list} className="channels" aria-label="Channels">
        {(home?.channels ?? []).map((channel) => (
          <li key={channel.id}>
            <button
              className={channel.muted ? "channel muted" : "channel"}
              aria-current={channel.id === current ? "page" : undefined}
              onClick={() => open(channel.id)}
            >
              <span aria-hidden="true">#</span>
              <span className="name" dir="auto" title={channel.name}>
                {channel.name}
              </span>
              {channel.muted && (
                <svg className="bell" viewBox="0 0 24 24" role="img" aria-label="Muted">
                  <path d="M6 17V11a6 6 0 0 1 12 0v6l2 2H4ZM10 22h4M3 3l18 18" />
                </svg>
              )}
              {unsent(channel.id) && channel.id !== current && <span className="unsent">Not sent</span>}
              {channel.for_you > 0 && (
                <span className="count you" role="img" aria-label="Someone mentioned or replied to you">
                  @
                </span>
              )}
              {channel.unread > 0 && (
                <span className="count" aria-label={newBelow(channel.unread)}>
                  {channel.unread}
                </span>
              )}
            </button>
            <Menu
              label={`Change # ${channel.name}`}
              choices={[
                { key: "mute" as const, words: channel.muted ? "Unmute" : "Mute" },
                ...(can ? [{ key: "rename" as const, words: "Rename" }] : []),
                // The first one can never go, so everyone always has a place to write.
                ...(can && channel.id !== FIRST ? [{ key: "remove" as const, words: "Delete" }] : []),
              ]}
              pick={(key) =>
                key === "mute"
                  ? mute(channel.id, !channel.muted)
                  : ask({ what: key === "rename" ? "rename" : "delete", id: channel.id })
              }
            />
          </li>
        ))}
      </ul>
      {can && home.deleted.length > 0 && (
        <button className="toggle deleted" onClick={() => ask({ what: "deleted" })}>
          Deleted channels ({home.deleted.length})
        </button>
      )}
    </>
  );
}

/** Whether they can still do that. Someone else may have been first, or taken away their role. */
export function possible(wanted: Wanted, home: Home) {
  if (!home.can_change_channels) return false;
  if (wanted.what === "deleted") return home.deleted.length > 0;
  return !("id" in wanted) || home.channels.some((channel) => channel.id === wanted.id);
}

/** `went` is called just before a channel is deleted, and `made` once there is a new one. */
export function ChannelPopup({ wanted, home, made, went, done }: {
  wanted: Wanted;
  home: Home;
  made: (id: string) => void;
  went: (id: string) => void;
  done: () => void;
}) {
  const channel = "id" in wanted ? home.channels.find((one) => one.id === wanted.id) : undefined;
  switch (wanted.what) {
    case "make":
      return <Name title="Make a channel" yes="Make channel" go={async (name) => made(await makeChannel(name))} done={done} />;
    case "rename":
      return channel && <Rename channel={channel} done={done} />;
    case "delete":
      return (
        channel && (
          <Ask
            title={`Delete # ${channel.name}?`}
            yes="Delete channel"
            deletes
            go={() => {
              went(channel.id);
              return deleteChannel(channel.id);
            }}
            done={done}
          >
            <ul className="facts">
              <li>It disappears for everyone, with all its messages.</li>
              <li>For 7 days, the owner or an admin can bring it back. After that, its messages are gone for good.</li>
            </ul>
          </Ask>
        )
      );
    case "deleted":
      return <DeletedPopup deleted={home.deleted} done={done} />;
  }
}

function Rename({ channel, done }: { channel: Channel; done: () => void }) {
  // As it was when they opened this, whatever someone else calls it meanwhile.
  const [{ id, name }] = useState(channel);
  return <Name title={`Rename # ${name}`} yes="Rename" first={name} go={(name) => renameChannel(id, name)} done={done} />;
}

function Name({ title, yes, first = "", go, done }: {
  title: string;
  yes: string;
  first?: string;
  go: (name: string) => Promise<void>;
  done: () => void;
}) {
  const [name, setName] = useState(first);
  return (
    <Ask title={title} yes={yes} ready={name.trim() !== "" && name !== first} go={() => go(name.trim())} done={done}>
      <label className="field">
        Name, up to 32 letters
        <input
          value={name}
          maxLength={LONGEST}
          autoComplete="off"
          spellCheck={false}
          onFocus={(event) => event.target.select()}
          onChange={(event) => setName(event.target.value)}
        />
      </label>
      {first === "" && <p>Everyone in the group can read and write in it.</p>}
      <p>Old names stay in the group&rsquo;s permanent record, so do not put anything private in a name.</p>
    </Ask>
  );
}

function DeletedPopup({ deleted, done }: { deleted: Deleted[]; done: () => void }) {
  const box = useRef<HTMLDialogElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);

  async function restore(id: string) {
    setBusy(true);
    setError("");
    try {
      await restoreChannel(id);
      box.current?.close();
    } catch (why) {
      setError(`${why}`);
      setBusy(false);
    }
  }

  return (
    <dialog ref={box} className="card" aria-labelledby="deleted" onClose={done}>
      <h1 id="deleted">Deleted channels</h1>
      <p>Bringing one back brings back its messages too, for everyone whose app still has them.</p>
      <ul className="list">
        {deleted.map(({ id, name, until }) => (
          <li key={id}>
            <span>
              <span className="name" dir="auto">
                # {name}
              </span>
              <span className="role">Until {dayAndTime(until)}</span>
            </span>
            <button className="plain" disabled={busy} aria-label={`Bring back # ${name}`} onClick={() => void restore(id)}>
              Bring back
            </button>
          </li>
        ))}
      </ul>
      <p className="error" role="alert">
        {error}
      </p>
      <div className="row">
        <button className="main" autoFocus onClick={() => box.current?.close()}>
          Done
        </button>
      </div>
    </dialog>
  );
}
