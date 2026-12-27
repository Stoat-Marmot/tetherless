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
  sent: number;
  text: string;
  state: "waiting" | "reached" | "stopped" | null;
};

export type Chat = { lines: Line[]; older: number };

export const getHome = () => invoke<Home>("home");
export const getMessages = () => invoke<Chat>("messages");
export const send = (text: string) => invoke<void>("send", { text });
export const onChange = (work: () => void) => listen("changed", work);
