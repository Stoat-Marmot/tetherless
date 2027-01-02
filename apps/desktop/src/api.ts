// Everything the window can ask the app for. The other side is src-tauri/src/view.rs.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Person = {
  id: string;
  name: string;
  /** The name could be mistaken for someone else's, so show the ID beside it. See `called`. */
  unclear: boolean;
  /** `name` is a private nickname. */
  nicknamed: boolean;
  /** What they call themselves. */
  chosen: string | null;
  /** Another text for each picture they choose, or null if they have none. See `getPicture`. */
  picture: string | null;
  role: "owner" | "admin" | null;
  you: boolean;
  /** They asked to be taken off the list, which an admin's app will do. */
  leaving: boolean;
  /** They compared codes. */
  checked: boolean;
  /** The digits to compare. Null for ourselves. */
  number: string | null;
  /** What those in the group whom this person let in are called, without ourselves. */
  invited: string[];
  /** The same for those whom they may have let in. The app cannot tell. */
  maybe_invited: string[];
  /** Who let them in, if the app knows for certain. */
  invited_by: string | null;
  link: "off" | "relay" | "direct";
  ping: number | null;
  /** What we may do about them now. */
  can: MemberChange[];
  /** Doing it also undoes recent changes that our app cannot use, by them or someone else. */
  undoes: boolean;
};

/** Someone who is no longer in the group, but whose messages or invites are still seen here. */
export type Left = Pick<Person, "id" | "name" | "unclear" | "nicknamed" | "chosen" | "picture">;

/**
 * Whom the app has heard from, before this person changes the group. With "nobody", the app refuses, and
 * with "no_admin", no other admin nor the owner has been there since it started or the PC slept. With
 * "nobody_for_long", nobody has for over a week, so it lets them.
 */
export type Company = "enough" | "no_admin" | "nobody" | "nobody_for_long";

export type MemberChange = "promote" | "demote" | "remove";

/** One of our own invites that nobody has used. What is in it stays in the app. */
export type Invite = {
  id: string;
  number: number;
  /** Seconds since 1970. */
  expires: number;
};

export type Made = Invite & { copied: boolean };

export type Home = {
  /** The profile is not open yet, and nothing else here is known. "choice" is for a new profile. */
  asks: "choice" | "passphrase" | null;
  /** `on` is whether the open profile has one. `always` is whether it cannot go without. */
  passphrase: { on: boolean; always: boolean };
  /** This copy of the profile is not used any more: they moved it, or the group lets another one in now. */
  stopped: "moved" | "replaced" | null;
  /** The open profile was never in a group, so a backup can take its place. */
  unused: boolean;
  /** They can save a backup, or move to another PC. */
  can_back_up: boolean;
  /** When they last did, in seconds since 1970. */
  backed_up: number | null;
  /** They own the group and it has no admin who is staying, so nobody could let them in on another PC. */
  needs_admin: boolean;
  /** Those who moved to another PC, until `sawMove`. */
  moves: Move[];
  /**
   * "removed" means that the chat is hidden, but comes back if they are let in again in time. "left" means
   * that they went themselves, see `parting`.
   */
  group: "unknown" | "none" | "in" | "removed" | "left";
  problem: string | null;
  notices: string[];
  can_write: boolean;
  on_relay: boolean;
  company: Company;
  people: Person[];
  left: Left[];
  /** What they want to be called, if they chose that. */
  my_name: string | null;
  can_invite: boolean;
  invites: Invite[];
  /** How many of our invites were cancelled because the group changed, until `sawCancelled`. */
  cancelled: number;
  /** How often the group moved to new keys and addresses since the profile was opened. */
  rolled: number;
  /** The first one is always there. Empty unless they are in a group. */
  channels: Channel[];
  can_change_channels: boolean;
  /** Those that they can bring back. */
  deleted: Deleted[];
  /** Who has not been online for 3 months, if they could remove them. */
  quiet: Pick<Person, "id" | "name">[];
  /** When the chat of a group they were removed from is deleted, in seconds since 1970. */
  deletes_at: number | null;
  /** What is left of a group that they left. */
  parting: Parting | null;
  /** They are the only one in the group, so they can delete it. */
  is_alone: boolean;
  /** They own the group, but this PC has the wrong keys for it, so they can delete it too. */
  may_start_over: boolean;
  /** Then nobody can give it the right ones either. */
  is_stuck: boolean;
  /** Null until the settings are known. */
  look: Look | null;
};

export type Parting = {
  /** They can still read the chat. */
  keep: boolean;
  /** A friend's app knows that they left. */
  told: boolean;
  /** They are off the member list. */
  done: boolean;
  /** They were an admin, so only the owner's app can take them off it. */
  by_owner: boolean;
};

/** How the window looks. Part of the settings. */
export type Look = {
  background: "dunes" | "plain";
  /** How much darker the background is, in percent. */
  dim: number;
  /** Whether the member list shows. */
  members: boolean;
};

/** `at` is when our app heard of it, in seconds since 1970. */
export type Move = { id: string; name: string; number: number; at: number };

export type Channel = {
  id: string;
  name: string;
  /** Other people's messages that they have not read. Not counted while they look at this channel. */
  unread: number;
  /** How many of those mention or answer them. */
  for_you: number;
  /** They only want to be told about those. */
  muted: boolean;
  /** When the first message was written that came after those they missed while they were away. */
  missed: number | null;
};

export type Deleted = {
  id: string;
  name: string;
  /** When its messages may be deleted, in seconds since 1970. */
  until: number;
};

/** Where a text has `code`, show the name. */
export type Mention = { code: string; name: string; you: boolean };

/** The start of the message that another one answers, or no number if it is not on this PC. */
export type Quote = { number: number | null; name: string; text: string };

export type Line = {
  /** Stays the same for as long as the message exists. */
  number: number;
  author: string;
  name: string;
  /** The same as for a person. */
  unclear: boolean;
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
  /** There is more to it, which needs a newer version. */
  partly: boolean;
  /** Whom the text mentions. */
  mentions: Mention[];
  answers: Quote | null;
  /** Someone mentions or answers them. */
  for_you: boolean;
  state: "waiting" | "reached" | "stopped" | null;
};

/** Late messages the person has not been shown: how many, the one furthest up, and the last to come. */
export type Late = { count: number; first: number; last: number };

/** Other people's messages that this person has not read, without the late ones. */
export type News = {
  /** The first one in the chat. */
  first: number;
  /** The last one that came. Reading to the end of the chat covers all up to this. */
  last: number;
  /** How many come after `lines`. */
  below: number;
};

export type Chat = {
  /** Part of a channel, in order. */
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

export type Settings = Look & {
  /** Notifications as a whole. */
  on: boolean;
  sound: boolean;
  shows: "nothing" | "who" | "message";
  on_x: "keep" | "quit";
  /** They were told that closing the window keeps the app running. Only the app changes this. */
  knows_x: boolean;
  /** "windows" goes by what Windows has. */
  colours: "windows" | "light" | "dark";
  /** Whether Windows starts the app. Null where it cannot. Only `startWithWindows` changes this. */
  starts: boolean | null;
};

/** The skin tone they picked, and the emoji they used last. Nobody else is told. */
export type SavedEmoji = { tone: number; recent: string[] };

export const getHome = () => invoke<Home>("home");
/** Makes the profile, with or without a passphrase. */
export const makeProfile = (passphrase: string | null) => invoke<void>("make_profile", { passphrase });
export const unlock = (passphrase: string) => invoke<void>("unlock", { passphrase });
/** Deletes the profile, if they typed what it takes. */
export const startAgain = (typed: string) => invoke<void>("start_again", { typed });
/** Null means none. Takes longer the more messages there are. */
export const changePassphrase = (current: string | null, now: string | null) =>
  invoke<void>("change_passphrase", { current, new: now });
/** Has them choose where a backup goes, or which one to open. Returns its name, or null if they chose none. */
export const pickBackup = (isNew: boolean, day = "") => invoke<string | null>("pick_backup", { new: isNew, day });
/** To the file they chose. With `moves`, this copy then stops. Takes longer the more messages there are. */
export const saveBackup = (passphrase: string, moves: boolean) => invoke<void>("save_backup", { passphrase, moves });
/** Whether the file they chose is a backup that this passphrase opens. */
export const checkBackup = (passphrase: string) => invoke<void>("check_backup", { passphrase });
/**
 * Makes the profile from it. `now` is the passphrase it gets on this PC, or null for none. A profile that
 * was never in a group is deleted for it, but only once the file was found good.
 */
export const restore = (passphrase: string, now: string | null) => invoke<void>("restore", { passphrase, new: now });
/** They go on with this copy of their profile after all. */
export const goOnHere = () => invoke<void>("use_this_pc");
export const sawMove = (id: string, number: number) => invoke<void>("saw_move", { id, number });
/**
 * Reads the messages in a channel around one of them. Without `around`, reads the last ones. They have read
 * everything up to `read`, even if that is not saved yet.
 */
export const getMessages = (channel: string, around: number | null, read: number) =>
  invoke<Chat>("messages", { channel, around, read });
/** The person has been told about every late message there up to `last`. */
export const sawLate = (channel: string, last: number) => invoke<void>("saw_late", { channel, last });
/** The person has read every message there up to `last`. Nobody else is told. */
export const readUpTo = (channel: string, last: number) => invoke<void>("read_up_to", { channel, last });
/** `answers` is the number of a message in the same channel. */
export const send = (channel: string, text: string, answers: number | null) =>
  invoke<void>("send", { channel, text, answers });
/** Returns the ID of the new one. */
export const makeChannel = (name: string) => invoke<string>("make_channel", { name });
export const renameChannel = (id: string, name: string) => invoke<void>("rename_channel", { id, name });
/** For everyone. Ask first. */
export const deleteChannel = (id: string) => invoke<void>("delete_channel", { id });
export const restoreChannel = (id: string) => invoke<void>("restore_channel", { id });
/** Nobody else is told. */
export const muteChannel = (id: string, muted: boolean) => invoke<void>("mute_channel", { id, muted });
/** They know that messages are missing there. */
export const sawMissed = (id: string) => invoke<void>("saw_missed", { id });
/** This person is still part of the group. Nobody else is told. */
export const stillHere = (id: string) => invoke<void>("still_here", { id });
/** Everyone in the group is told, now or once they join one. */
export const setMyName = (name: string) => invoke<void>("set_my_name", { name });
/** Reads a file for their picture, and returns it smaller, as a JPEG to choose a part of. */
export const openPicture = (file: Uint8Array) => invoke<ArrayBuffer>("open_picture", file);
/** Uses a square part of what `openPicture` returned. Everyone in the group is told. */
export const setMyPicture = (from: Uint8Array, x: number, y: number, side: number) =>
  invoke<void>("set_my_picture", from, { headers: { part: `${x},${y},${side}` } });
export const removeMyPicture = () => invoke<void>("set_my_picture", new Uint8Array());
/** A JPEG that our own app drew, or nothing if they have no picture. */
export const getPicture = (id: string) => invoke<ArrayBuffer>("picture", { id });
/** An empty one takes it away. Nobody else is told. */
export const setNickname = (id: string, name: string) => invoke<void>("set_nickname", { id, name });
export const makeGroup = () => invoke<void>("make_group");
/** Ask first. `keep` is whether the chat stays on this PC. */
export const leaveGroup = (keep: boolean) => invoke<void>("leave_group", { keep });
/** Deletes the chat that they kept when they left. */
export const deleteKeptChat = () => invoke<void>("delete_kept_chat");
/** Deletes what is left of a group they were removed from or left, or one that only they are in. */
export const deleteGroup = () => invoke<void>("delete_group");
/** Makes an invite and copies it. */
export const makeInvite = () => invoke<Made>("invite");
/** Only until `forgetInvite`. Says whether it was copied. */
export const copyInvite = (id: string) => invoke<boolean>("copy_invite", { id });
export const forgetInvite = (id: string) => invoke<void>("forget_invite", { id });
export const cancelInvite = (id: string) => invoke<void>("cancel_invite", { id });
/** Does nothing if it is already so. `undoes` is whether they were told that it undoes something. */
export const changeMember = (id: string, change: MemberChange, undoes: boolean) =>
  invoke<void>("change_member", { id, change, undoes });
/** `number` is what they compared. Nobody else is told. */
export const setChecked = (id: string, number: string, checked: boolean) =>
  invoke<void>("set_checked", { id, number, checked });
export const sawCancelled = () => invoke<void>("saw_cancelled");
/** Can take a minute. Says whether they are in, which is no after `stopJoining`. */
export const join = (text: string) => invoke<boolean>("join", { text });
export const stopJoining = () => invoke<void>("stop_joining");
/** Whether this window still has a message that they sent. Then the app asks before closing. */
export const setUnsent = (any: boolean) => invoke<void>("unsent", { any });
export const close = () => invoke<void>("close");
/** They want to close the window, but a message is still unsent. */
export const onClosing = (work: () => void) => listen("closing", work);
/** The window was taken away, but the app keeps running. */
export const onHidden = (work: () => void) => listen("hidden", work);
/** The window is back. If they clicked a notification, it says about which channel. */
export const onShown = (work: (channel: string | null) => void) =>
  listen<string | null>("shown", ({ payload }) => work(payload));
/** They used the menu by the clock to turn notifications on or off, and it did not work. */
export const onUnswitched = (work: (why: string) => void) =>
  listen<string>("unswitched", ({ payload }) => work(payload));
/** They clicked the X for the first time, and the app will keep running. */
export const onKeeping = (work: () => void) => listen("keeping", work);
export const keepRunning = () => invoke<void>("keep_running");
/** Says how much room the page needs while the window is small, in real pixels. */
export const fit = (width: number, height: number) => invoke<void>("fit", { width, height });
/** The window is about to grow. Until `blank`, it waits a moment. */
export const onGrowing = (work: () => void) => listen("growing", work);
export const blank = (still: boolean) => invoke<void>("blank", { still });
export const quit = () => invoke<void>("quit");
/** Says which channel the window shows, if any, and whether it has the keyboard. Returns whether they are using it. */
export const setUsing = (chat: string | null, focus: boolean) => invoke<boolean>("using", { chat, focus });
export const getSettings = () => invoke<Settings | null>("saved_settings");
export const changeSettings = (change: Partial<Settings>) => invoke<void>("change_settings", { change });
export const startWithWindows = (on: boolean) => invoke<void>("start_with_windows", { on });
/** Saves what they changed, if anything, and says what is saved then. `used` is an emoji they just used. */
export const savedEmoji = (used: string | null = null, tone: number | null = null) =>
  invoke<SavedEmoji>("saved_emoji", { used, tone });
/** In their own browser. The app checks it first. */
export const openLink = (url: string) => invoke<void>("open_link", { url });
export const copyLink = (url: string) => invoke<void>("copy_link", { url });
export const onChange = (work: () => void) => listen("changed", work);
