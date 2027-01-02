import { useEffect, useInsertionEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  type Chat,
  close,
  forgetInvite,
  getHome,
  changeSettings,
  type Home,
  type Look,
  type Made,
  makeInvite,
  muteChannel,
  onChange,
  onClosing,
  onHidden,
  onKeeping,
  onShown,
  onUnswitched,
  readUpTo,
  ready,
  sawCancelled,
  sawMissed,
  sawMove,
  send,
  setUnsent,
  setUsing,
  stillHere,
} from "./api";
import { alreadyIn, arrivals, isOver, wasDeleted, withNames } from "./arrivals";
import { CheckButton, CheckPopup, CodesPopup, others } from "./Check";
import { ChannelPopup, Channels, FIRST, possible, type Wanted } from "./Channels";
import { Backdrop } from "./Dunes";
import { front } from "./front";
import { InvitePopup, Invites } from "./Invites";
import { canLeave, DeleteKept, LeavePopup } from "./Leave";
import { type Asked, Former, Member, MemberPopup, openMenu } from "./Members";
import { NamePopup } from "./Names";
import { Messages, type View } from "./Messages";
import { onPainted } from "./painted";
import { forgetPictures, Picture, Pictured, pictured } from "./Picture";
import { saver } from "./reader";
import { refresher, watcher } from "./refresh";
import { type Kind, Moved, SaveBackup } from "./Backup";
import { ChangePassphrase, Lock, type Way } from "./Lock";
import { KeepRunning, SettingsPage } from "./Settings";
import { Start } from "./Start";
import { cancelledNotice, missedNotice, movedNotice, quietNotice } from "./words";
import { Write } from "./WriteBox";
import { type Draft, isUnsent, writer } from "./write";

const EMPTY: Draft = { text: "", error: "", waiting: 0 };

/** What they write in a channel and what they have read there. It stays while they are in another one. */
function box(channel: string, tell: (part: Partial<Kept>) => void, sent: (known: number | null) => void) {
  return {
    writing: writer((text, answers) => send(channel, text, answers), (draft) => tell({ draft }), sent),
    saving: saver(
      (last) => readUpTo(channel, last),
      (why) =>
        tell({ unsaved: why && `This could not be saved, so messages you have read may say "New" again later: ${why}` }),
    ),
  };
}

type Kept = { draft: Draft; unsaved: string };

/** Starts afresh once a group is deleted, so that nothing about it is left in the next one. */
export function App() {
  const [start, setStart] = useState<{ after: number; home?: Home }>({ after: 0 });
  function over(home: Home) {
    forgetPictures();
    setStart(({ after }) => ({ after: after + 1, home }));
  }
  return <Group key={start.after} first={start.home} over={over} />;
}

/** `first` is what is known already. `over` is called when the group they were in is deleted. */
function Group({ first, over }: { first?: Home; over: (home: Home) => void }) {
  const [home, setHome] = useState(first);
  /** The channel they went to, even if the app has not listed it yet. */
  const [picked, setPicked] = useState(FIRST);
  const channels = home?.channels ?? [];
  const channel = channels.find((one) => one.id === picked) ?? channels[0];
  const current = channel?.id ?? FIRST;
  /** By channel. */
  const [kept, setKept] = useState<Record<string, Kept>>({});
  const boxes = useRef(new Map<string, ReturnType<typeof box>>());
  function boxOf(id: string) {
    let found = boxes.current.get(id);
    if (!found) {
      found = box(
        id,
        (part) => setKept((kept) => ({ ...kept, [id]: { draft: EMPTY, unsaved: "", ...kept[id], ...part } })),
        (known) => view.current?.channel === id && view.current.sent(known),
      );
      boxes.current.set(id, found);
    }
    return found;
  }
  /** The messages on the screen. */
  const view = useRef<View>(undefined);
  /** Which channel each answer is for. */
  const [asked] = useState(() => new WeakMap<Chat, View>());
  const [failed, setFailed] = useState("");
  const [deaf, setDeaf] = useState(false);
  /** The first messages are there. */
  const [read, setRead] = useState(false);
  const grouped = useRef(false);
  /** They tried to close the window while a message was unsent. */
  const [closing, setClosing] = useState(false);
  /** What they just changed about how the window looks, until the app has saved it. */
  const [restyled, setRestyled] = useState<Partial<Look>>({});
  const look = home?.look ? { ...home.look, ...restyled } : null;
  const members = look?.members ?? true;
  const [unstyled, setUnstyled] = useState("");
  const styling = useRef<{
    part: Partial<Look>;
    timer?: ReturnType<typeof setTimeout>;
    /** It is saved, and every answer from this one on has it. */
    from?: number;
  }>({ part: {} });
  /** How often the app was asked for everything about the group, and which answer is which. */
  const [turns] = useState(() => ({ last: 0, of: new WeakMap<Home, number>() }));
  /** Shows at once, and is saved once they stop moving the slider. */
  function restyle(part: Partial<Look>) {
    const now = styling.current;
    now.part = { ...now.part, ...part };
    now.from = undefined;
    setRestyled(now.part);
    setUnstyled("");
    clearTimeout(now.timer);
    now.timer = setTimeout(async () => {
      const saved = now.part;
      try {
        await changeSettings(saved);
        // Unless they changed something again since. An answer that is on its way may be from before.
        if (now.part === saved) now.from = turns.last + 1;
        void load(false);
      } catch (why) {
        const text = `This could not be saved: ${why}`;
        // The notes are behind the settings.
        if (inSettings.current) setUnstyled(text);
        else setNotes((notes) => [...notes, text].slice(-3));
        if (now.part !== saved) return;
        now.part = {};
        setRestyled({});
      }
    }, 300);
  }
  /** They use an invite to the group that they are in, as far as their app knows. */
  const [again, setAgain] = useState(false);
  /** They left the group and read what they kept of it, but now want another one. */
  const [moving, setMoving] = useState(false);
  /** They want to leave the group, or delete what they kept of it, until they say yes or no. */
  const [going, setGoing] = useState<"leave" | "delete">();
  /** Their app has heard since then that they were removed, so it also says when they are back. */
  const heard = useRef(false);
  /** The chat is behind the page for opening the profile, or for making or joining a group. */
  const parted = home?.group === "left";
  /** They kept the chat, and can only read it. */
  const reads = parted && !!home.parting?.keep;
  // Who is in it now is no longer theirs to know.
  const listing = members && !parted;
  /** They are being let in. The app may say that they are in the group before they can write. */
  const [entering, setEntering] = useState(false);
  const page = useRef("");
  if (!entering) page.current = again ? "again" : (home?.group ?? "");
  const out =
    again ||
    entering || !!home?.asks || home?.group === "none" || home?.group === "removed" || (parted && (!reads || moving));
  /** Another copy of the profile is used now. They can still read what this one has. */
  const stopped = !!home?.stopped;
  const [reading, setReading] = useState(false);
  const away = stopped ? !reading : out;
  const [settings, setSettings] = useState(false);
  /** The chat is out of sight, so nothing in it can be read. */
  const elsewhere = away || settings;
  /** They clicked the X, and are told that the app keeps running. */
  const [keeping, setKeeping] = useState(false);
  /** What they are doing to the passphrase, and what came of it. */
  const [changing, setChanging] = useState<Way>();
  const working = useRef(false);
  /** The profile is being opened, and the window has not grown yet. */
  const opening = useRef(false);
  const [changed, setChanged] = useState("");
  /** They are saving a backup or moving, and what came of it. */
  const [backing, setBacking] = useState<Kind>();
  const [saved, setSaved] = useState("");
  /** They have a backup, so they are asked for that first. */
  const [restoring, setRestoring] = useState(false);
  /** They just made a group, and have not said what they think of a backup. */
  const [suggests, setSuggests] = useState(false);
  const [notes, setNotes] = useState<string[]>([]);
  /** Set while they are told that the group moves to new keys. */
  const [rolling, setRolling] = useState(0);
  const rolled = useRef(first?.group === "in" ? first.rolled : undefined);
  const [news] = useState(() => {
    const news = arrivals();
    if (first) news(first);
    return news;
  });
  /** The invite they just made, and whether the list had it yet. */
  const [made, setMade] = useState<Made>();
  const listed = useRef(false);
  /** What they want to do about someone, until they say yes or no. */
  const [chosen, setChosen] = useState<Asked>();
  /** Whom they are giving a name, until they say yes or no. Without an ID, it is their own. */
  const [naming, setNaming] = useState<{ id?: string }>();
  /** They do not want to choose a name now. */
  const [unnamed, setUnnamed] = useState(false);
  /** Whose safety number they want to see. Without an ID, they still have to pick someone. */
  const [checking, setChecking] = useState<{ id?: string }>();
  /** The same about channels. */
  const [wanted, setWanted] = useState<Wanted>();
  const [load] = useState(() =>
    refresher({
      async getHome() {
        const turn = ++turns.last;
        const home = await getHome();
        turns.of.set(home, turn);
        return home;
      },
      async getMessages() {
        const from = view.current!;
        const chat = await from.get();
        asked.set(chat, from);
        return chat;
      },
      showChat(chat) {
        const from = asked.get(chat);
        // They have gone to another channel since, and these messages must not show up there.
        if (from && from === view.current) {
          from.show(chat);
          // While the profile is being opened, there is nothing yet.
          if (grouped.current) setRead(true);
        } else void load(true);
      },
      showHome: (home) => {
        // The chat does not fit in the small window. `done` reads this again.
        if (opening.current && !home.asks) return;
        const before = rolled.current;
        rolled.current = home.group === "in" ? home.rolled : undefined;
        if (before !== undefined && home.group === "in" && home.rolled > before) setRolling(home.rolled);
        const more = news(home);
        // The member list says it too, so the oldest ones can go.
        if (home.group === "removed") heard.current = true;
        setNotes((notes) => {
          const left = notes.filter((note) => !isOver(note, more, home)).map((note) => withNames(note, home));
          const same = left.length === notes.length && left.every((note, i) => note === notes[i]);
          return more.length || !same ? [...left, ...more].slice(-3) : notes;
        });
        grouped.current = home.group === "in" || home.group === "left";
        setHome(home);
        const { from } = styling.current;
        if (from !== undefined && turns.of.get(home)! >= from) {
          styling.current.part = {};
          styling.current.from = undefined;
          setRestyled({});
        }
      },
      showProblem: setFailed,
    }),
  );
  useEffect(() => {
    const changes = watcher(() => onChange(changed), (everything) => void load(everything), setDeaf);
    function changed() {
      void load(true);
    }
    const tick = setInterval(() => {
      changes.tick();
      for (const { saving } of boxes.current.values()) saving.retry();
    }, 2000);
    return () => {
      clearInterval(tick);
      changes.stop();
    };
  }, [load]);

  /** There is more to see than an empty window or group, or it takes too long. */
  const [late, setLate] = useState(false);
  const drawn = late || failed !== "" || !!home?.asks || stopped || (home?.group === "in" || reads ? read : !!home && home.group !== "unknown");
  useEffect(() => {
    const timer = setTimeout(() => setLate(true), 800);
    return () => clearTimeout(timer);
  }, []);
  // Before anything in it gets the keyboard, which nothing that is invisible can have.
  useInsertionEffect(() => {
    if (drawn) document.documentElement.classList.add("drawn");
  }, [drawn]);
  useLayoutEffect(() => {
    // The box was there before the messages, and could not have it yet.
    if (drawn && document.activeElement === document.body) document.querySelector("textarea")?.focus();
  }, [drawn]);
  useEffect(() => (drawn ? onPainted(() => void ready().catch(() => undefined)) : undefined), [drawn]);

  /** What they may be looking at, and whether they are using the window. */
  const showing = useRef<string | null>(null);
  const using = useRef(false);
  const watching = useRef<ReturnType<typeof front>>(undefined);
  const isHere = () => using.current && showing.current !== null;
  // Before the page is drawn, so that nothing behind the settings can count as read.
  useLayoutEffect(() => {
    showing.current = elsewhere ? null : current;
    const here = isHere();
    view.current?.here(here);
    if (here) void load(true);
    watching.current?.look();
  }, [elsewhere, current]);

  useEffect(() => {
    let away = false;
    const watch = front(
      // Once the window is hidden, only `shown` brings them back, whatever the app says.
      async () => (await setUsing(away ? null : showing.current, document.hasFocus())) && !away,
      (is) => {
        // It would look as if they could type here.
        document.body.classList.toggle("behind", !is);
        using.current = is;
        view.current?.here(isHere());
        if (isHere()) void load(true);
      },
    );
    watching.current = watch;
    // The page may not notice that its window is gone, and then messages would count as read.
    const hidden = onHidden(() => {
      away = true;
      watch.gone();
    }).catch(() => undefined);
    const shown = onShown((channel) => {
      away = false;
      setSettings(false);
      if (channel) setPicked(channel);
      watch.look();
    }).catch(() => undefined);
    return () => {
      watch.stop();
      void hidden.then((end) => end?.());
      void shown.then((end) => end?.());
    };
  }, [load]);

  /** What each channel was called when it was last there. */
  const names = useRef(new Map<string, string>());
  /** The one that they are deleting themselves. */
  const deleting = useRef<string>(undefined);
  useEffect(() => {
    if (home?.group !== "in") return;
    for (const { id, name } of home.channels) names.current.set(id, name);
    const name = names.current.get(picked);
    // Without a name, it was just made and is not listed yet.
    if (name === undefined || home.channels.some(({ id }) => id === picked)) return;
    setPicked(FIRST);
    if (deleting.current !== picked) {
      const draft = !!kept[picked]?.draft.text && !isLost(picked);
      setNotes((notes) => [...notes, wasDeleted(name, draft)].slice(-3));
    }
  }, [home, picked]);
  // What could not be sent there would be out of sight, and lost once the window closes.
  useEffect(() => {
    if (home?.group !== "in") return;
    for (const [id, { writing }] of boxes.current) {
      if (home.channels.some((one) => one.id === id)) continue;
      const text = writing.take();
      const from = names.current.get(id);
      const where = from === undefined ? "a channel that was deleted" : `# ${from}, which was deleted`;
      if (!text) continue;
      boxOf(FIRST).writing.give(text, `This was not sent. You wrote it in ${where}.`);
    }
  }, [home, kept]);

  useEffect(() => {
    const stop = onKeeping(() => {
      // Only one thing at a time in front of the chat.
      setMade(undefined);
      setChosen(undefined);
      setNaming(undefined);
      setChecking(undefined);
      setWanted(undefined);
      setGoing(undefined);
      setKeeping(true);
    }).catch(() => undefined);
    return () => void stop.then((end) => end?.());
  }, []);

  useEffect(() => {
    const say = (why: string) => setNotes((notes) => [...notes.filter((note) => note !== why), why].slice(-3));
    const stop = onUnswitched(say).catch(() => undefined);
    return () => void stop.then((end) => end?.());
  }, []);

  // Someone used it, or it was cancelled or ran out.
  const gone = made && home && !home.invites.some((invite) => invite.id === made.id);
  useEffect(() => {
    if (made && !gone) listed.current = true;
    if (gone && listed.current) forget();
  }, [made, gone]);

  const people = home?.people ?? [];
  const left = home?.left ?? [];
  const pictures = useMemo(() => pictured([...people, ...left]), [home]);
  /** Nobody, once it is done or no longer possible. */
  const about = chosen && people.find((person) => person.id === chosen.id && person.can.includes(chosen.change));
  useEffect(() => {
    if (chosen && home && !about) setChosen(undefined);
  }, [chosen, home, about]);
  const named = naming?.id === undefined ? undefined : [...people, ...left].find((person) => person.id === naming.id);
  /** Not for someone who is out, or while another page is in front of the chat. */
  const canName = !!naming && !away && (naming.id === undefined || !!named);
  useEffect(() => {
    if (naming && home && !canName) setNaming(undefined);
  }, [naming, home, canName]);
  const compared = checking?.id === undefined ? undefined : others(people).find((person) => person.id === checking.id);
  const canCheck = !!checking && !away && (checking.id === undefined ? others(people).length > 0 : !!compared);
  useEffect(() => {
    if (checking && home && !canCheck) setChecking(undefined);
  }, [checking, home, canCheck]);
  const change = wanted && home && possible(wanted, home) ? wanted : undefined;
  useEffect(() => {
    if (wanted && home && !change) setWanted(undefined);
  }, [wanted, home, change]);

  useEffect(() => {
    if (!parted) setMoving(false);
    // What came of it is said there.
    else setSettings(false);
  }, [parted]);
  const leaves = going === "leave" && !!home && !stopped && canLeave(home);
  const deletes = going === "delete" && reads;
  useEffect(() => {
    if (going && home && !leaves && !deletes) setGoing(undefined);
  }, [going, home, leaves, deletes]);

  async function invite() {
    const made = await makeInvite();
    if (asking.current) {
      const what = made.copied ? "An invite was copied." : "An invite was made, but it could not be copied.";
      setNotes((notes) => [...notes, `${what} It is in the list of unused invites.`]);
      return void forgetInvite(made.id).catch(() => {});
    }
    listed.current = false;
    setMade(made);
    void load(false);
  }

  function forget() {
    setMade(undefined);
    void load(false);
  }

  // Nothing can be sent to a group they are not in, and the question would be behind that page.
  const isLost = (id: string) => !!kept[id] && isUnsent(kept[id].draft);
  /** The channel with something unsent, first of all the one on the screen. */
  const ended = parted || (out && !stopped);
  const lost = ended ? undefined : [current, ...channels.map(({ id }) => id)].find(isLost);
  // In a deleted channel, it is still being sent.
  const unsent = !ended && Object.keys(kept).some(isLost);
  const latest = useRef({ lost });
  const hadGroup = useRef(false);
  useLayoutEffect(() => {
    if (home?.group === "in" || home?.group === "removed" || home?.group === "left") hadGroup.current = true;
    if (home?.group === "none" && hadGroup.current) over(home);
  }, [home]);
  /** The question about closing is on the screen, and a popup would cover it. */
  const asking = useRef(false);
  const inSettings = useRef(false);
  useLayoutEffect(() => {
    inSettings.current = settings;
    latest.current = { lost };
    asking.current = closing && unsent;
  });
  useLayoutEffect(() => {
    setReading(false);
    if (stopped) setSettings(false);
  }, [stopped]);
  useEffect(() => {
    if (home && !home.asks && !home.unused) setRestoring(false);
  }, [home]);
  useEffect(() => {
    void setUnsent(unsent).catch(() => {});
    if (!unsent) setClosing(false);
  }, [unsent]);
  useEffect(() => {
    const stop = onClosing(() => {
      setClosing(true);
      // Nothing may be in front of the question.
      setSettings(false);
      setReading(true);
      setKeeping(false);
      setMade(undefined);
      setChosen(undefined);
      setNaming(undefined);
      setChecking(undefined);
      setWanted(undefined);
      setGoing(undefined);
      const lost = latest.current.lost;
      if (lost) setPicked(lost);
      if (!working.current) {
        setChanging(undefined);
        setBacking(undefined);
      }
    }).catch(() => undefined);
    return () => void stop.then((end) => end?.());
  }, []);

  // The buttons for it go away, and the keyboard would be left nowhere.
  const asksName = home?.group === "in" && !stopped && home.my_name === null && !unnamed;
  const askedName = useRef(false);
  useEffect(() => {
    if (asksName) askedName.current = true;
    if (asksName || naming || !askedName.current) return;
    askedName.current = false;
    if (!elsewhere && document.activeElement === document.body) document.querySelector("textarea")?.focus();
  }, [asksName, naming, elsewhere]);

  // Whatever had the keyboard in front of the chat is gone, and it would be left nowhere.
  useEffect(() => {
    if (elsewhere || document.activeElement !== document.body) return;
    const next = document.querySelector<HTMLElement>(".notice.problem button");
    if (next) next.focus({ preventScroll: true });
    else view.current?.focus();
  }, [elsewhere, drawn]);

  // The browser's own menu can reload the page, which would lose the draft. Copy and paste stay.
  useEffect(() => {
    const menu = (event: MouseEvent) => {
      const at = event.target;
      const writing = at instanceof HTMLTextAreaElement || (at instanceof HTMLInputElement && !!at.closest(".field"));
      if (!writing && !getSelection()?.toString()) event.preventDefault();
    };
    document.addEventListener("contextmenu", menu);
    return () => document.removeEventListener("contextmenu", menu);
  }, []);

  const quiet = home?.quiet[0];
  const saving = (work: Promise<void>) =>
    void work.then(
      () => load(false),
      (why) => setNotes((notes) => [...notes, `This could not be saved: ${why}`].slice(-3)),
    );
  const problem = failed || (stopped ? null : home?.problem);
  const backs = restoring && !!home?.unused;
  return (
    <Pictured value={pictures}>
      <Backdrop look={look} />
      {home && (home.asks || backs) && (
        <Lock
          // It stays when the empty profile makes way for the backup.
          key={restoring ? "backup" : home.asks}
          home={home}
          failed={failed}
          backup={restoring}
          leave={() => setRestoring(false)}
          opening={opening}
          done={() => void load(true)}
        />
      )}
      {home?.stopped && !reading && (
        <Moved key={home.stopped} home={home} failed={failed} read={() => setReading(true)} done={() => void load(true)} />
      )}
      {out && home && !home.asks && !stopped && !backs && (
        <Start
          // Hearing that they were removed must not stop what they are doing about it.
          key={page.current}
          home={home}
          failed={failed}
          again={again}
          made={() => setSuggests(true)}
          backup={() => setRestoring(true)}
          enters={setEntering}
          done={(joined) => {
            if (again && joined && !heard.current) setNotes(alreadyIn);
            setAgain(false);
            setMoving(false);
            void load(true);
          }}
        />
      )}
      {changing && (
        <ChangePassphrase
          way={changing}
          working={working}
          home={home}
          close={(note) => {
            setChanging(undefined);
            if (!note) return;
            // They may have left the settings meanwhile.
            if (inSettings.current) setChanged(note);
            else setNotes((notes) => [...notes, note]);
            void load(false);
          }}
        />
      )}
      {backing && (
        <SaveBackup
          kind={backing}
          working={working}
          home={home}
          close={(note) => {
            setBacking(undefined);
            if (note) {
              setSuggests(false);
              if (inSettings.current) setSaved(note);
              else setNotes((notes) => [...notes, note].slice(-3));
            }
            void load(false);
          }}
        />
      )}
      {keeping && <KeepRunning done={() => setKeeping(false)} />}
      {about && chosen && home && (
        <MemberPopup
          key={`${chosen.id} ${chosen.change}`}
          person={about}
          change={chosen.change}
          company={home.company}
          only={!people.some((one) => one.role && !one.you && one.id !== about.id)}
          say={(note) => setNotes((notes) => [...notes, note].slice(-3))}
          done={() => {
            setChosen(undefined);
            void load(false);
          }}
        />
      )}
      {leaves && (
        <LeavePopup
          home={home}
          done={() => {
            setGoing(undefined);
            void load(true);
          }}
        />
      )}
      {deletes && (
        <DeleteKept
          done={() => {
            setGoing(undefined);
            void load(true);
          }}
        />
      )}
      {naming && canName && home && (
        <NamePopup
          key={naming.id ?? "me"}
          who={named}
          mine={home.my_name}
          done={() => {
            setNaming(undefined);
            void load(true);
          }}
        />
      )}
      {checking && canCheck && (
        compared ? (
          <CheckPopup
            key={compared.id}
            person={compared}
            done={() => {
              setChecking(undefined);
              void load(false);
            }}
          />
        ) : (
          <CodesPopup
            people={people}
            pick={(id) => setChecking({ id })}
            // Picking someone closes this one too.
            done={() => setChecking((now) => (now?.id === undefined ? undefined : now))}
          />
        )
      )}
      {change && home && (
        <ChannelPopup
          // Another one starts afresh.
          key={JSON.stringify(change)}
          wanted={change}
          home={home}
          made={setPicked}
          went={(id) => (deleting.current = id)}
          done={() => {
            setWanted(undefined);
            void load(true);
          }}
        />
      )}
      {made && <InvitePopup key={made.id} made={made} done={forget} />}
      <main className={`${listing ? "" : "no-members"} ${away ? "away" : ""}`}>
        <nav className="panel side">
          <h1>Your group</h1>
          <Channels
            home={home}
            current={settings ? undefined : current}
            unsent={(id) => isLost(id) && kept[id]!.draft.error !== ""}
            open={(id) => {
              setSettings(false);
              setPicked(id);
            }}
            ask={setWanted}
            mute={(id, muted) =>
              void muteChannel(id, muted).then(
                () => load(false),
                (why) => setNotes((notes) => [...notes, `This could not be saved: ${why}`].slice(-3)),
              )
            }
          />
          <div className="me">
            <Picture id={people.find((one) => one.you)?.id} name={home?.my_name ?? "You"} />
            <span className="who">
              <span className="name" dir="auto" title={home?.my_name ?? undefined}>
                {home?.my_name ?? "You"}
              </span>
              <span className="role">{home?.on_relay ? "Connected to a relay" : "Not connected to a relay"}</span>
            </span>
          </div>
          {!stopped && <button className="plain open-settings" aria-pressed={settings} onClick={() => setSettings(!settings)}>
            Settings
          </button>}
        </nav>

        {settings && <SettingsPage
            home={home}
            look={look}
            restyle={restyle}
            unsaved={unstyled}
            leave={() => setGoing("leave")}
            note={changed}
            saved={saved}
            backUp={(kind) => {
              setSaved("");
              setBacking(kind);
            }}
            name={() => setNaming({})}
            change={(way) => {
              setChanged("");
              setChanging(way);
            }}
            again={() => {
              setSettings(false);
              heard.current = false;
              setAgain(true);
            }}
            done={() => {
              setSettings(false);
              setUnstyled("");
            }}
          />}
        <section className={settings ? "panel chat behind" : "panel chat"}>
          <header>
            <h2 dir="auto"># {channel?.name ?? "general"}</h2>
            {home?.group === "in" && <CheckButton people={people} open={(id) => setChecking({ id })} />}
            {!parted && (
              <button className="toggle" aria-pressed={members} onClick={() => restyle({ members: !members })}>
                Members
              </button>
            )}
          </header>
          {home?.notices.map((notice, i) => (
            <p className="notice" key={i}>
              {notice}
            </p>
          ))}
          {notes.length > 0 && (
            <div className="notice" role="status">
              {notes.map((note, i) => (
                <p key={i}>{note}</p>
              ))}
              <button onClick={() => setNotes([])}>OK</button>
            </div>
          )}
          {stopped && (
            <p className="notice stopped">
              You can read the messages on this PC, but it gets no new ones.{" "}
              <button onClick={() => setReading(false)}>Back</button>
            </p>
          )}
          {home?.moves.map((move) => (
            <p className="notice moved" key={`${move.id} ${move.number}`}>
              {movedNotice(move)}{" "}
              <button onClick={() => void sawMove(move.id, move.number).then(() => load(false), setFailed)}>OK</button>
            </p>
          ))}
          {suggests && !stopped && home?.group === "in" && home.backed_up === null && (
            <p className="notice backup">
              {home.needs_admin
                ? "If this PC breaks, your group has no owner. Once a friend has joined, make them an admin and save a backup. You find it in Settings."
                : "If this PC breaks, you lose your messages and your place in the group. A backup keeps them safe."}{" "}
              {!home.needs_admin && <button onClick={() => setBacking("save")}>Save a backup</button>}
              <button onClick={() => setSuggests(false)}>{home.needs_admin ? "OK" : "Not now"}</button>
            </p>
          )}
          {asksName && (
            <p className="notice unnamed">
              Your friends see you as a code, because you have not chosen a name.
              <span>
                <button onClick={() => setNaming({})}>Choose a name</button>
                <button onClick={() => setUnnamed(true)}>Not now</button>
              </span>
            </p>
          )}
          {!!home?.cancelled && (
            <p className="notice cancelled">
              {cancelledNotice(home.cancelled, home.can_invite)}{" "}
              <button onClick={() => void sawCancelled().then(() => load(false), setFailed)}>OK</button>
            </p>
          )}
          {channel && channel.missed !== null && (
            <p className="notice missed">
              {missedNotice(channel.missed)}{" "}
              <button onClick={() => saving(sawMissed(channel.id))}>OK</button>
            </p>
          )}
          {quiet && (
            <p className="notice unnamed quiet" key={quiet.id}>
              {quietNotice(quiet.name)}
              <span>
                <button onClick={() => saving(stillHere(quiet.id))}>Still here</button>
                <button
                  onClick={() => {
                    if (!members) restyle({ members: true });
                    openMenu(quiet.id);
                  }}
                >
                  Manage
                </button>
              </span>
            </p>
          )}
          <Messages
            key={current}
            channel={current}
            home={home}
            load={load}
            saving={boxOf(current).saving}
            here={isHere}
            view={view}
            answer={
              home?.can_write
                ? (to) => {
                    boxOf(current).writing.answer(to);
                    document.querySelector("textarea")?.focus();
                  }
                : undefined
            }
          >
            <div className="rolling" role="status">
              {rolling > 0 && (
                <p key={rolling} onAnimationEnd={() => setRolling(0)}>
                  Rolling to new keys
                </p>
              )}
            </div>
          </Messages>
          {kept[current]?.unsaved && <p className="notice">{kept[current].unsaved}</p>}
          {deaf && <p className="notice">New messages may take a few seconds to show up here.</p>}
          {problem && (
            <p className={reads && !failed ? "notice problem unnamed" : "notice problem"}>
              {problem}
              {reads && !failed && (
                <span>
                  <button onClick={() => setMoving(true)}>Join or make a group</button>
                  <button onClick={() => setGoing("delete")}>Delete this chat</button>
                </span>
              )}
            </p>
          )}
          {stopped && !!kept[current]?.draft.text.trim() && (
            <div className="notice left-over">
              <p>You wrote this here, but it was never sent:</p>
              <p className="wrote" dir="auto">{kept[current].draft.text}</p>
            </div>
          )}
          {closing && unsent && (
            <p className="notice closing" role="alert">
              A message you wrote has not been sent. If you close now, it may be lost.{" "}
              <button
                autoFocus
                onClick={() => {
                  setClosing(false);
                  // So it asks again next time.
                  void setUnsent(true);
                  // This button is about to go away, and the keyboard would be left nowhere.
                  document.querySelector("textarea")?.focus();
                }}
              >
                Keep open
              </button>
              <button onClick={() => void close()}>Close anyway</button>
            </p>
          )}
          {home?.can_write && (
            <Write
              key={`write ${current}`}
              draft={kept[current]?.draft ?? EMPTY}
              people={people}
              forget={() => boxOf(current).writing.answer()}
              type={boxOf(current).writing.type}
              submit={() => void boxOf(current).writing.submit(view.current?.last() ?? null)}
            />
          )}
        </section>

        {listing && (
          <aside className="panel members">
            <h2>Members, {people.length}</h2>
            <ul>
              {people.map((person) => (
                <Member
                  key={person.id}
                  person={person}
                  ask={(change) => setChosen({ id: person.id, change })}
                  name={() => setNaming({ id: person.id })}
                  check={() => setChecking({ id: person.id })}
                />
              ))}
            </ul>
            {left.length > 0 && (
              <section className="left" aria-labelledby="left">
                <h2 id="left">Left the group, {left.length}</h2>
                <ul>
                  {left.map((person) => (
                    <Former key={person.id} person={person} name={() => setNaming({ id: person.id })} />
                  ))}
                </ul>
              </section>
            )}
            {home?.can_invite && (
              <Invites invites={home.invites} make={invite} changed={() => void load(false)} />
            )}
          </aside>
        )}
      </main>
    </Pictured>
  );
}
