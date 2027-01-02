// Stands in for the app behind the window. It runs in the page before anything else, with `setup`
// from the test. The messages are made up.
(() => {
  const setup = window.setup;
  const PAGE = 100;
  const START = 1_790_000_000;
  const line = (number, more) => ({
    number,
    author: "sam",
    name: "Sam",
    unclear: false,
    you: false,
    sent: START + number * 60,
    arrived: START + number * 60,
    late: false,
    clocks_differ: false,
    text: `message ${number}`,
    partly: false,
    mentions: [],
    answers: null,
    for_you: false,
    state: null,
    ...more,
  });
  /** The channel that every group has. What is in it is in `app` itself. */
  const FIRST = "0".repeat(32);
  const app = {
    channels: [{ id: FIRST, name: "general", unread: 0, for_you: 0, muted: false, missed: null }],
    can_change_channels: false,
    deleted: [],
    quiet: [],
    /** What is in the other channels, by ID. */
    rooms: {},
    room: (channel) => (channel === FIRST ? app : app.rooms[channel]),
    lines: Array.from({ length: setup.count ?? 300 }, (_, i) => line(i + 1)),
    read: setup.read ?? setup.count ?? 300,
    unseenLate: [],
    /** Whether our window is really in front. The page can think that it has the keyboard anyway. */
    front: setup.front ?? true,
    focus: setup.focus ?? setup.front ?? true,
    /** Commands that fail, and those that do not answer until `answer` is called. */
    fail: new Set(setup.fail),
    hold: new Set(),
    held: [],
    /** What the window saved, and how often it tried. */
    saved: [],
    tries: 0,
    unsent: false,
    /** Each text that was sent, with the number of what it answers. */
    sent: [],
    closed: false,
    handlers: [],
    /** Everything the window asked for, by name. */
    asked: [],
    group: setup.group ?? "in",
    can_write: setup.group === undefined,
    can_invite: false,
    people: [],
    company: "enough",
    left: [],
    my_name: setup.my_name === undefined ? "Robin" : setup.my_name,
    /** What was done about members, in order. */
    changes: [],
    invites: [],
    cancelled: 0,
    rolled: 0,
    asks: setup.asks ?? null,
    stopped: setup.stopped ?? null,
    broken: setup.broken ?? null,
    unused: setup.group === "none",
    backed_up: null,
    needs_admin: setup.needs_admin ?? false,
    moves: [],
    /** The name of the file they choose, or null if they choose none. */
    picks: "my.tetherless",
    /** What was asked about backups, in order, and the passphrase that the chosen one has. */
    backups: [],
    backup_secret: "old horse battery",
    /** How much room it asked for. */
    fits: [],
    /** The passphrase, if there is one. */
    secret: setup.secret ?? null,
    always: setup.always ?? false,
    /** Whether the window says that they are looking at the chat. */
    using: null,
    emoji: { tone: 0, recent: [] },
    settings: {
      on: true,
      sound: true,
      shows: "who",
      on_x: "keep",
      knows_x: false,
      colours: "windows",
      background: "dunes",
      dim: 0,
      members: true,
      starts: false,
    },
    /** What is left of a group that they left. */
    parting: setup.group === "left" ? { keep: true, told: false, done: false, by_owner: false } : null,
    /** "hidden" or "quit", once the window asked for that. */
    ended: null,
    /** What joining says: true, false, or why not. */
    joins: true,
    copies: true,
    /** What was copied last. */
    copied: null,
    stop: null,
    /** The picture of each person, by ID, and each part that they chose for their own. */
    pictures: {},
    parts: [],
    /** The links that were opened. */
    opened: [],

    /** Someone's messages come. `at` is where the first goes, counted from the end. */
    add(count, { at = 0, late = false, channel = FIRST, ...more } = {}) {
      const room = app.room(channel);
      const place = room.lines.length - at;
      const next = app.next();
      const added = Array.from({ length: count }, (_, i) => line(next + i, { late, ...more }));
      room.lines.splice(place, 0, ...added);
      if (late) room.unseenLate.push(...added.map((l) => l.number));
      app.fire("changed");
      return next;
    },
    /** No two messages have the same number, whatever channel they are in. */
    next: () => Math.max(0, ...[app, ...Object.values(app.rooms)].flatMap((room) => room.lines.map((l) => l.number))) + 1,
    /** Someone makes a channel. `id` is one letter or digit. */
    channel(id, name, count = 0, more) {
      id = id.repeat(32);
      const first = app.next();
      const lines = Array.from({ length: count }, (_, i) => line(first + i, { text: `${name} ${i + 1}` }));
      app.rooms[id] ??= { lines, read: more?.read ?? first + count - 1, unseenLate: [] };
      app.channels.push({ id, name, unread: more?.unread ?? 0, for_you: more?.for_you ?? 0, muted: false, missed: null });
      app.fire("changed");
      return id;
    },
    /** Someone deletes it. */
    drop(id) {
      app.deleted.push({ ...app.channels.find((one) => one.id === id), until: START });
      app.channels = app.channels.filter((one) => one.id !== id);
      app.fire("changed");
    },
    person: (id, more) => ({
      id,
      name: more?.you ? "You" : id,
      unclear: false,
      nicknamed: false,
      chosen: null,
      picture: null,
      role: null,
      you: false,
      leaving: false,
      checked: false,
      number: more?.you ? null : Array.from({ length: 12 }, (_, i) => `${id.charCodeAt(0)}${i}`.padStart(5, "0")).join(" "),
      invited: [],
      maybe_invited: [],
      invited_by: null,
      link: "off",
      ping: null,
      can: [],
      undoes: false,
      ...more,
    }),
    fire(event, payload = null) {
      if (event === "shown") app.front = true;
      for (const [name, handler] of app.handlers) if (name === event) window[`_${handler}`]({ event, payload });
    },
    use(is) {
      app.front = app.focus = is;
      dispatchEvent(new Event(is ? "focus" : "blur"));
    },
    answer() {
      app.hold.clear();
      for (const go of app.held.splice(0)) go();
    },
  };
  window.app = app;
  window.FIRST = FIRST;
  document.hasFocus = () => app.focus;
  // It gives up after 20 seconds, which is long for a test.
  const wait = window.setTimeout;
  const times = { 20_000: 2000, ...(setup.patient && { 800: 60_000 }) };
  window.setTimeout = (work, time, ...rest) => wait(work, times[time] ?? time, ...rest);

  function messages({ channel, around, read }) {
    const room = app.room(channel);
    const known = Math.max(room.read, read);
    if (app.group === "removed" || (app.parting && !app.parting.keep)) return { lines: [], older: false, newer: false, late: null, read: known, news: null };
    const middle = around === null ? -1 : room.lines.findIndex((l) => l.number === around);
    const from = Math.max(0, (middle < 0 ? room.lines.length : middle) - PAGE);
    const to = middle < 0 ? room.lines.length : Math.min(room.lines.length, middle + PAGE + 1);
    const fresh = room.lines.filter((l) => l.number > known && !l.you && !l.late);
    const late = room.lines.filter((l) => room.unseenLate.includes(l.number));
    return {
      lines: room.lines.slice(from, to),
      older: from > 0,
      newer: to < room.lines.length,
      late: late.length
        ? { count: late.length, first: late[0].number, last: Math.max(...late.map((l) => l.number)) }
        : null,
      read: known,
      news: fresh.length
        ? {
            first: fresh[0].number,
            last: Math.max(...fresh.map((l) => l.number)),
            below: fresh.filter((l) => room.lines.indexOf(l) >= to).length,
          }
        : null,
    };
  }

  const commands = {
    "plugin:event|listen": ({ event, handler }) => {
      app.handlers.push([event, handler]);
      return handler;
    },
    "plugin:event|unlisten": ({ eventId }) => {
      app.handlers = app.handlers.filter(([, handler]) => handler !== eventId);
    },
    home: () => ({
      asks: app.asks,
      passphrase: { on: !app.asks && app.secret !== null, always: app.always },
      opening: !app.asks && app.group === "unknown" && !app.broken,
      stopped: app.asks ? null : app.stopped,
      unused: !app.asks && app.unused,
      can_back_up: app.can_write && !app.stopped,
      backed_up: app.backed_up,
      needs_admin: app.needs_admin,
      moves: app.moves,
      problem: { removed: "You are no longer in this group.", left: "You left this group." }[app.group] ?? app.broken,
      notices: [],
      on_relay: true,
      group: app.asks ? "unknown" : app.group,
      can_write: app.can_write && !app.stopped,
      can_invite: app.can_invite,
      people: app.people,
      company: app.company,
      left: app.left,
      my_name: app.my_name,
      invites: app.invites,
      cancelled: app.cancelled,
      rolled: app.rolled,
      channels: app.group === "in" || app.parting?.keep ? app.channels : [],
      can_change_channels: app.can_change_channels,
      deleted: app.deleted,
      quiet: app.quiet,
      deletes_at: app.group === "removed" ? 1893456000 : null,
      parting: app.parting,
      is_alone: app.group === "in" && app.people.length === 1 && app.people[0].role === "owner",
      look: app.asks ? null : { background: app.settings.background, dim: app.settings.dim, members: app.settings.members },
    }),
    make_profile: ({ passphrase }) => {
      Object.assign(app, { asks: null, secret: passphrase });
      app.fire("changed");
    },
    pick_backup: ({ new: isNew, day }) => {
      app.backups.push([isNew ? "save" : "open", day]);
      return app.picks;
    },
    save_backup: ({ passphrase, moves }) => {
      app.backups.push(["saved", passphrase, moves]);
      app.backed_up = START;
      if (moves) app.stopped = "moved";
      app.fire("changed");
    },
    check_backup: ({ passphrase }) => {
      if (passphrase !== app.backup_secret) throw "That isn't the passphrase of this backup.";
    },
    restore: ({ passphrase, new: now }) => {
      app.backups.push(["restored", passphrase, now]);
      Object.assign(app, { asks: null, secret: now, group: "in", can_write: true, unused: false });
      app.fire("changed");
    },
    use_this_pc: () => {
      app.stopped = null;
      app.fire("changed");
    },
    saw_move: ({ id, number }) => {
      app.moves = app.moves.filter((one) => one.id !== id || one.number !== number);
    },
    unlock: ({ passphrase }) => {
      if (passphrase !== app.secret) throw "That passphrase isn't right.";
      app.asks = null;
      app.fire("changed");
    },
    start_again: ({ typed }) => {
      if (typed !== "DELETE") throw "Type DELETE in capitals to confirm. Nothing was deleted.";
      Object.assign(app, { asks: "choice", secret: null, group: "none", can_write: false, lines: [line(1)] });
    },
    change_passphrase: ({ current, new: now }) => {
      if (current !== app.secret) throw "That passphrase isn't right. Nothing was changed.";
      app.secret = now;
      app.fire("changed");
    },
    set_my_name: ({ name }) => {
      if (name === "...") throw "A name needs a letter or number in it, and at most 32 characters.";
      app.my_name = name.trim();
      app.fire("changed");
    },
    open_picture: (file) => {
      if (file.length < 50) throw "Tetherless cannot read this file.";
      return file.slice().buffer;
    },
    set_my_picture(file, { headers } = {}) {
      const me = app.people.find((one) => one.you);
      app.parts.push(headers?.part ?? null);
      me.picture = file.length ? `${app.parts.length}` : null;
      app.pictures[me.id] = file;
      app.fire("changed");
    },
    picture: ({ id }) => (app.pictures[id] ?? new Uint8Array()).slice().buffer,
    set_nickname: ({ id, name }) => {
      const person = [...app.people, ...app.left].find((one) => one.id === id);
      Object.assign(person, { name: name || (person.chosen ?? id), nicknamed: name !== "" });
      app.fire("changed");
    },
    leave_group: ({ keep }) => {
      Object.assign(app, { group: "left", can_write: false, people: [], parting: { keep, told: false, done: false, by_owner: false } });
      if (!keep) app.lines = [];
      app.fire("changed");
    },
    delete_kept_chat: () => {
      Object.assign(app, { lines: [], parting: { ...app.parting, keep: false } });
      app.fire("changed");
    },
    delete_group: () => {
      Object.assign(app, { group: "none", lines: [], parting: null, people: [] });
    },
    make_group: () => {
      Object.assign(app, { group: "in", can_write: true, can_invite: true, people: [app.person("me", { you: true, role: "owner" })] });
    },
    invite: () => {
      const number = app.invites.length + 1;
      const made = { id: `i${number}`, number, expires: Math.floor(Date.now() / 1000) + 86400 };
      app.invites.push(made);
      if (app.copies) app.copied = made.id;
      return { ...made, copied: app.copies };
    },
    copy_invite: ({ id }) => {
      if (app.copies) app.copied = id;
      return app.copies;
    },
    forget_invite: () => {},
    cancel_invite: ({ id }) => {
      app.invites = app.invites.filter((invite) => invite.id !== id);
    },
    change_member: ({ id, change }) => {
      app.changes.push([id, change]);
      const person = app.people.find((one) => one.id === id);
      if (change === "remove") app.people = app.people.filter((one) => one !== person);
      else person.role = change === "promote" ? "admin" : null;
    },
    set_checked: ({ id, number, checked }) => {
      const person = app.people.find((one) => one.id === id);
      if (person?.number !== number) throw "no such person";
      person.checked = checked;
    },
    saw_cancelled: () => {
      app.cancelled = 0;
    },
    join: async () => {
      if (app.joins === "wait") return new Promise((done) => (app.joined = done, app.stop = () => done(false)));
      if (app.joins !== true) throw app.joins;
      const people = [app.person("me", { you: true }), app.person("sam", { role: "owner" })];
      Object.assign(app, { group: "in", can_write: true, people, parting: null });
      return true;
    },
    stop_joining: () => app.stop?.(),
    messages,
    saw_late: ({ channel, last }) => {
      const room = app.room(channel);
      room.unseenLate = room.unseenLate.filter((number) => number > last);
    },
    read_up_to: ({ channel, last }) => {
      const room = app.room(channel);
      room.read = Math.max(room.read, last);
      app.saved.push(last);
    },
    send: ({ channel, text, answers }) => {
      if (!app.channels.some((one) => one.id === channel)) throw "This channel was deleted";
      const room = app.room(channel);
      const to = room.lines.find((l) => l.number === answers);
      const mentions = app.people
        .filter((one) => text.includes(`@${one.id}`))
        .map((one) => ({ code: `@${one.id}`, name: one.name, you: one.you }));
      app.sent.push([text, answers]);
      room.lines.push(
        line(app.next(), { text, mentions, you: true, answers: to ? { number: to.number, name: to.name, text: to.text } : null }),
      );
      app.fire("changed");
    },
    make_channel: ({ name }) => {
      if (app.channels.some((one) => one.name === name)) throw "There is already a channel with this name.";
      return app.channel(`${app.channels.length}`, name);
    },
    rename_channel: ({ id, name }) => {
      app.channels.find((one) => one.id === id).name = name;
      app.fire("changed");
    },
    mute_channel: ({ id, muted }) => {
      app.channels.find((one) => one.id === id).muted = muted;
    },
    saw_missed: ({ id }) => {
      app.channels.find((one) => one.id === id).missed = null;
    },
    still_here: ({ id }) => {
      app.quiet = app.quiet.filter((one) => one.id !== id);
    },
    delete_channel: ({ id }) => app.drop(id),
    restore_channel: ({ id }) => {
      const { until, ...back } = app.deleted.find((one) => one.id === id);
      app.deleted = app.deleted.filter((one) => one.id !== id);
      app.channels.push(back);
      app.fire("changed");
    },
    unsent: ({ any }) => {
      app.unsent = any;
    },
    using: ({ chat }) => {
      app.using = app.front ? chat : null;
      return app.front;
    },
    saved_emoji: ({ used, tone }) => {
      if (used !== null) app.emoji.recent = [used, ...app.emoji.recent.filter((one) => one !== used)].slice(0, 24);
      if (tone !== null) app.emoji.tone = tone;
      return app.emoji;
    },
    saved_settings: () => app.settings,
    change_settings: ({ change }) => {
      app.settings = { ...app.settings, ...change };
    },
    start_with_windows: ({ on }) => {
      app.settings.starts = on;
    },
    open_link: ({ url }) => {
      app.opened.push(url);
    },
    copy_link: ({ url }) => {
      app.copied = url;
    },
    keep_running: () => {
      app.ended = "hidden";
      app.fire("hidden");
    },
    blank: ({ still }) => {
      app.still = still;
    },
    ready: () => {
      app.ready ??= document.querySelector("#root").innerText;
    },
    fit: (size) => {
      app.fits.push(size);
    },
    quit: () => {
      app.ended = "quit";
    },
    close: () => {
      app.closed = true;
    },
  };
  let next = 1;
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    transformCallback(work) {
      window[`_${next}`] = work;
      return next++;
    },
    async invoke(command, args, options) {
      if (command === "read_up_to") app.tries += 1;
      app.asked.push(command);
      await new Promise((done) => wait(done, 10));
      if (app.hold.has(command)) await new Promise((done) => app.held.push(done));
      if (app.fail.has(command)) throw "the disk is full";
      return structuredClone(await commands[command](args, options)) ?? null;
    },
  };
})();
