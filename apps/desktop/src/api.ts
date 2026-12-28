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

export type Chat = {
  /** From some message up to the newest one. */
  lines: Line[];
  /** Whether there are more before these. */
  older: boolean;
  /** Late messages that have not been looked at yet, from the top. */
  late: number[];
};

export const getHome = () => invoke<Home>("home");
/** Reads from message `from`, or a page before it if `more`. Without `from`, reads the last page. */
export const getMessages = (from: number | null, more: boolean) => invoke<Chat>("messages", { from, more });
export const sawLate = (number: number) => invoke<void>("saw_late", { number });
export const send = (text: string) => invoke<void>("send", { text });
export const onChange = (work: () => void) => listen("changed", work);
