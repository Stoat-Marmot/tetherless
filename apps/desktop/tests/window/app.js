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
    state: null,
    ...more,
  });
  const app = {
    lines: Array.from({ length: setup.count ?? 300 }, (_, i) => line(i + 1)),
    read: setup.read ?? setup.count ?? 300,
    unseenLate: [],
    front: setup.front ?? true,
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
    fire(event) {
      for (const [name, handler] of app.handlers) if (name === event) window[`_${handler}`]({ event, payload: null });
    },
    use(is) {
      app.front = is;
      dispatchEvent(new Event(is ? "focus" : "blur"));
    },
    answer() {
      app.hold.clear();
      for (const go of app.held.splice(0)) go();
    },
  };
  window.app = app;
  document.hasFocus = () => app.front;
  // It gives up after 20 seconds, which is long for a test.
  const wait = window.setTimeout;
  window.setTimeout = (work, time, ...rest) => wait(work, time === 20_000 ? 2000 : time, ...rest);

  function messages({ around, read }) {
    app.read = Math.max(app.read, 0);
    const known = Math.max(app.read, read);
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
    home: () => ({ problem: null, notices: [], can_write: true, on_relay: true, people: [] }),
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
      await new Promise((done) => wait(done, 10));
      if (app.hold.has(command)) await new Promise((done) => app.held.push(done));
      if (app.fail.has(command)) throw "the disk is full";
      return structuredClone(commands[command](args)) ?? null;
    },
  };
})();
