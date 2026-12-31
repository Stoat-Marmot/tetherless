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
    you: false,
    sent: START + number * 60,
    arrived: START + number * 60,
    late: false,
    clocks_differ: false,
    text: `message ${number}`,
    partly: false,
    state: null,
    ...more,
  });
  const app = {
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
    closed: false,
    handlers: [],
    /** Everything the window asked for, by name. */
    asked: [],
    group: setup.group ?? "in",
    can_write: setup.group === undefined,
    can_invite: false,
    people: [],
    /** What was done about members, in order. */
    changes: [],
    invites: [],
    cancelled: 0,
    rolled: 0,
    unread: 0,
    asks: setup.asks ?? null,
    /** How much room it asked for. */
    fits: [],
    /** The passphrase, if there is one. */
    secret: setup.secret ?? null,
    always: setup.always ?? false,
    /** Whether the window says that they are looking at the chat. */
    using: null,
    settings: { on: true, sound: true, shows: "who", on_x: "keep", knows_x: false },
    /** "hidden" or "quit", once the window asked for that. */
    ended: null,
    /** What joining says: true, false, or why not. */
    joins: true,
    copies: true,
    /** What was copied last. */
    copied: null,
    stop: null,

    /** Someone's messages come. `at` is where the first goes, counted from the end. */
    add(count, { at = 0, late = false, ...more } = {}) {
      const place = app.lines.length - at;
      const next = Math.max(...app.lines.map((l) => l.number)) + 1;
      const added = Array.from({ length: count }, (_, i) => line(next + i, { late, ...more }));
      app.lines.splice(place, 0, ...added);
      if (late) app.unseenLate.push(...added.map((l) => l.number));
      app.fire("changed");
      return next;
    },
    person: (id, more) => ({
      id,
      name: more?.you ? "You" : id,
      role: null,
      you: false,
      checked: false,
      invited_by: null,
      link: "off",
      ping: null,
      can: [],
      undoes: false,
      ...more,
    }),
    fire(event) {
      if (event === "shown") app.front = true;
      for (const [name, handler] of app.handlers) if (name === event) window[`_${handler}`]({ event, payload: null });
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
  document.hasFocus = () => app.focus;
  // It gives up after 20 seconds, which is long for a test.
  const wait = window.setTimeout;
  window.setTimeout = (work, time, ...rest) => wait(work, time === 20_000 ? 2000 : time, ...rest);

  function messages({ around, read }) {
    app.read = Math.max(app.read, 0);
    const known = Math.max(app.read, read);
    if (app.group === "removed") return { lines: [], older: false, newer: false, late: null, read: known, news: null };
    const middle = around === null ? -1 : app.lines.findIndex((l) => l.number === around);
    const from = Math.max(0, (middle < 0 ? app.lines.length : middle) - PAGE);
    const to = middle < 0 ? app.lines.length : Math.min(app.lines.length, middle + PAGE + 1);
    const fresh = app.lines.filter((l) => l.number > known && !l.you && !l.late);
    const late = app.lines.filter((l) => app.unseenLate.includes(l.number));
    return {
      lines: app.lines.slice(from, to),
      older: from > 0,
      newer: to < app.lines.length,
      late: late.length
        ? { count: late.length, first: late[0].number, last: Math.max(...late.map((l) => l.number)) }
        : null,
      read: known,
      news: fresh.length
        ? {
            first: fresh[0].number,
            last: Math.max(...fresh.map((l) => l.number)),
            below: fresh.filter((l) => app.lines.indexOf(l) >= to).length,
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
      problem: app.group === "removed" ? "You are no longer in this group." : null,
      notices: [],
      on_relay: true,
      group: app.asks ? "unknown" : app.group,
      can_write: app.can_write,
      can_invite: app.can_invite,
      people: app.people,
      invites: app.invites,
      cancelled: app.cancelled,
      rolled: app.rolled,
      unread: app.unread,
      deletes_at: app.group === "removed" ? 1893456000 : null,
    }),
    make_profile: ({ passphrase }) => {
      Object.assign(app, { asks: null, secret: passphrase });
      app.fire("changed");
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
    delete_group: () => {
      Object.assign(app, { group: "none", lines: [] });
    },
    make_group: () => {
      Object.assign(app, { group: "in", can_write: true, can_invite: true, people: [app.person("me", { you: true })] });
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
    saw_cancelled: () => {
      app.cancelled = 0;
    },
    join: async () => {
      if (app.joins === "wait") return new Promise((done) => (app.joined = done, app.stop = () => done(false)));
      if (app.joins !== true) throw app.joins;
      const people = [app.person("me", { you: true }), app.person("sam", { role: "owner" })];
      Object.assign(app, { group: "in", can_write: true, people });
      return true;
    },
    stop_joining: () => app.stop?.(),
    messages,
    saw_late: ({ last }) => {
      app.unseenLate = app.unseenLate.filter((number) => number > last);
    },
    read_up_to: ({ last }) => {
      app.read = Math.max(app.read, last);
      app.saved.push(last);
    },
    send: ({ text }) => {
      app.lines.push(line(Math.max(...app.lines.map((l) => l.number)) + 1, { text, you: true }));
      app.fire("changed");
    },
    unsent: ({ any }) => {
      app.unsent = any;
    },
    using: ({ chat }) => {
      app.using = chat && app.front;
      return app.front;
    },
    saved_settings: () => app.settings,
    change_settings: ({ change }) => {
      app.settings = { ...app.settings, ...change };
    },
    keep_running: () => {
      app.ended = "hidden";
      app.fire("hidden");
    },
    blank: ({ still }) => {
      app.still = still;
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
    async invoke(command, args) {
      if (command === "read_up_to") app.tries += 1;
      app.asked.push(command);
      await new Promise((done) => wait(done, 10));
      if (app.hold.has(command)) await new Promise((done) => app.held.push(done));
      if (app.fail.has(command)) throw "the disk is full";
      return structuredClone(await commands[command](args)) ?? null;
    },
  };
})();
