// Everything the window can ask the app for. The other side is src-tauri/src/view.rs.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Person = {
  id: string;
  name: string;
  role: "owner" | "admin" | null;
  you: boolean;
  link: "off" | "relay" | "direct";
  ping: number | null;
};

export type Home = {
  problem: string | null;
  notices: string[];
  can_write: boolean;
  on_relay: boolean;
  people: Person[];
};

export type Line = {
  /** Stays the same for as long as the message exists. */
  number: number;
  author: string;
  name: string;
  you: boolean;
  /** Seconds since 1970, by the author's clock. */
  sent: number;
  /** When it reached this PC. */
  arrived: number;
  /** It went above messages that were already here. */
  late: boolean;
  /** It says it was written in the future. */
  clocks_differ: boolean;
  text: string;
  state: "waiting" | "reached" | "stopped" | null;
};

/** Late messages the person has not been shown: how many, the one furthest up, and the last to come. */
export type Late = { count: number; first: number; last: number };

/** Other people's messages that this person has not read, without the late ones. */
export type News = {
  /** The first one in the chat, when it was written by its author's clock, and when it came. */
  first: number;
  sent: number;
  arrived: number;
  /** The last one that came. Reading to the end of the chat covers all up to this. */
  last: number;
  /** How many come after `lines`. */
  below: number;
};

export type Chat = {
  /** Part of the chat, in order. */
  lines: Line[];
  /** Whether there are more before these. */
  older: boolean;
  /** Whether there are more after these. */
  newer: boolean;
  late: Late | null;
  /** They have read every message up to this number. */
  read: number;
  news: News | null;
};

export const getHome = () => invoke<Home>("home");
/** Reads the messages around one of them. Without `around`, reads the last ones. */
export const getMessages = (around: number | null) => invoke<Chat>("messages", { around });
/** The person has been told about every late message up to `last`. */
export const sawLate = (last: number) => invoke<void>("saw_late", { last });
/** The person has read every message up to `last`. Nobody else is told. */
export const readUpTo = (last: number) => invoke<void>("read_up_to", { last });
export const send = (text: string) => invoke<void>("send", { text });
export const onChange = (work: () => void) => listen("changed", work);
