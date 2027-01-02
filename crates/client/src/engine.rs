//! Everything one device knows and decides about its community. No networking.
//!
//! Items arrive from anyone, in any order. The engine checks them, stores them, reads what it
//! can, and says what else needs doing. `docs/PROTOCOL.md` describes the rules.

mod away;
mod leaving;
mod pictures;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tetherless_core::{
    Change, Channel, ChannelId, Denied, Header, HeaderId, InsertError, Later, Leave, Log, MemberId,
    Moved, Rank, Roster, SignedHeader, Step, is_channel_name, is_person_name, takes_power_from,
};
use tetherless_crypto::{
    Address, Group, Identity, Invite, InviteSecret, KEEP_EPOCHS, MAX_PAYLOAD, Mls, Name, Newcomer,
    Payload, Rejoin, SignedAddress, SignedName, SignedPicture, Verifier, key_package,
};
use tetherless_store::{
    Held, Mark, Marks, MlsStorage, Profile, forget_key_packages, mls_storage, rusqlite,
};

use crate::{
    Error,
    backoff::Backoff,
    order::{self, Added, MAX_AFTER, Tag, Text},
    show::named_in,
    stats::{Confirmations, Timings},
};

pub use leaving::Parting;
use leaving::{COMING_BACK, Leaving, forget_parting};

/// How long members carry each other's encrypted messages.
pub const CARRY_SECONDS: u64 = 7 * 24 * 60 * 60;
pub const INVITE_SECONDS: u64 = 24 * 60 * 60;
/// Longest text a person can send, in bytes.
pub const MAX_TEXT: usize = 8 * 1024;
/// Fits the longest text or request, with its signature and padding.
const MAX_BODY: usize = 32 * 1024;
/// Most posts kept from one person in `CARRY_SECONDS`. Posts we cannot read could be from anyone,
/// so they share one limit. Someone who sends too many then only stops their own.
const MAX_SHARE: u64 = 10_000;
/// Far longer than anyone carries a post, so a peer has no older ones left to offer us.
const LIST_SECONDS: u64 = 4 * CARRY_SECONDS;
/// Most post IDs to tell a peer at once. They must fit in one frame.
pub(crate) const MAX_LISTED: usize = 200_000;
/// Most past epochs to keep keys for. They are saved together each time any of them changes, so
/// many of them would slow down every message.
const MAX_PAST_EPOCHS: u32 = 30;
/// Most posts named in one request, so the request itself stays under `MAX_BODY`.
const MAX_MISSING: usize = 500;
/// Most answers named in one request, for the same reason.
const MAX_ANSWERED: usize = 400;
/// Most earlier copies that a message sent again may name.
const MAX_COPIES: usize = 64;
/// How many characters of a message are shown above an answer to it.
const QUOTED: usize = 300;
/// Most people that one message may name.
const MAX_MENTIONS: usize = 256;
/// Most posts that we note as answered by one person, and as many again that they told us about and
/// we still lack. They may be made up.
const MAX_CLAIMS: u64 = MAX_SHARE;
/// How many more times to ask for a post we could not read, once a week. Requests are carried for
/// only a week, and its author may be away for longer.
const ASK_AGAIN: i64 = 4;

const PENDING: i64 = 0;
const READ: i64 = 1;
const UNREADABLE: i64 = 2;
const REQUESTED: i64 = 3;
/// Its author is far ahead of what we have read. See `read_far`.
const FAR: i64 = 4;
/// Sent before we joined, or while we were removed. We only carry it, and it has its own limit.
const NOT_OURS: i64 = 5;
/// Asked for before, and to be asked for again, after any we have not asked for yet.
const ASK_ONCE_MORE: i64 = 6;
/// Sent after a change to the group that only a newer version understands. Read after updating.
const AFTER_LATER: i64 = 7;
/// Most of our own share that sending messages again may use. Otherwise someone who keeps asking
/// could use all of it, and nobody would take our new messages.
const MAX_AGAIN: u64 = MAX_SHARE / 2;

/// How many of those to send at once, so that thousands do not freeze the app.
const AGAIN_AT_ONCE: usize = 200;

/// How much of a limit must be free before we ask again for what it made us refuse. Peers then
/// send all of that, so asking for every free place would cost far too much.
const WORTH_ASKING: u64 = MAX_SHARE / 10;
/// How far the clock may be from the times we know, or from the clocks of others.
const CLOCK_SETTLES: u64 = 24 * 60 * 60;
/// On how many days the app has to be online, with a clock that is further off, until we believe it.
/// Counted like this, a clock that jumps again gains one day at most, and it does not matter how long or
/// how often the app is open. It may be wrong now, and then dates would be right again once it is
/// corrected.
const CLOCK_DAYS: u64 = 3;
/// The same for a clock that went back. Nothing is deleted at once if that is wrong, only dated anew,
/// and an invite made while the clock was ahead would work until then.
const CLOCK_BACK_DAYS: u64 = 2;
/// The same if the members we are connected to say that it is wrong. Not for ever, or a few of them
/// could make us keep old keys.
const CLOCK_DISPUTED: u64 = 7;
/// How long until it is another day. Less than 24 hours, for someone who is there every evening.
const ANOTHER_DAY: u64 = 20 * 60 * 60;

/// How often to ask for messages we cannot read. Junk looks the same as a message we missed, and
/// every member would ask for it.
const ASKING: Backoff = Backoff::new(10, 60 * 60);
const LOOKING_FAR: Backoff = Backoff::new(30, 60 * 60);
/// How often one person can be added back. Each time is a permanent step in the log.
const ADDING_BACK: Backoff = Backoff::new(60, 24 * 60 * 60);
/// How often the app tries to repair the group by itself while `Engine::wrong_members` holds.
const REPAIRING: Backoff = Backoff::new(60, 60 * 60);
/// Most repairs in one step. Each may carry a request of almost 7 KB, and a step has a size limit.
const MAX_REPAIRS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PostId(pub [u8; 32]);

/// Something members pass between each other. Carriers can check it but never read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Item {
    Step {
        signed: Vec<u8>,
        payload: Option<Vec<u8>>,
    },
    Post {
        step: HeaderId,
        body: Vec<u8>,
    },
    Rejoin(Rejoin),
    Address(SignedAddress),
    Name(SignedName),
    Leave(Leave),
    /// Like `Rejoin`, for a profile that was moved to another PC or restored from a backup.
    Move(Rejoin, Moved),
    Picture(SignedPicture),
}

impl Item {
    pub fn post_id(&self) -> Option<PostId> {
        match self {
            Self::Post { step, body } => Some(post_id(*step, body)),
            _ => None,
        }
    }
}

/// What is inside an encrypted post, after one byte that says which version of this list it uses.
///
/// New kinds go at the end, and `KINDS` counts them. Changing an existing kind needs a new version.
///
/// Every kind and version from now on starts with a `Label` and then the `ChannelId` it is in, so
/// apps that do not know it can still show that something is there. After an update, its message is
/// in the chat already, under the same tag and with `partly` set. `show` completes that one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Content {
    Text(Text),
    /// Where to reach the author: always their relay-only endpoint. `since` is when they moved there.
    Presence {
        endpoint: [u8; 32],
        relay: String,
        since: u64,
    },
    /// Posts the author was entitled to read but could not, because of a split.
    Missing(Vec<PostId>),
    /// Text that was sent before, and the posts that carried it then.
    TextAgain {
        text: Text,
        replaces: Vec<PostId>,
    },
    /// Like `Missing`, with who says they have already answered, by position in the list. Anyone
    /// can claim that about someone else's post, so only that person may take it as answered.
    MissingAgain {
        posts: Vec<PostId>,
        answered: Vec<(u16, MemberId)>,
        /// Whose `Copies` we have seen for a post without having read any of them.
        lacking: Vec<(u16, MemberId)>,
    },
    /// Which posts carried the same message as `post`. Whoever has read one of them does not need
    /// it again. Sent first if someone who joined since would be able to read another copy.
    Copies {
        post: PostId,
        all: Vec<PostId>,
    },
    /// Text in any channel, or that answers or names someone. The rest of what is in the first one is
    /// still sent as `Text`.
    Said(Said),
    /// The same for `Said` as `TextAgain` is for `Text`.
    SaidAgain {
        said: Said,
        replaces: Vec<PostId>,
    },
}

/// Text with where it was said, and what else belongs to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Said {
    /// The text itself, so every app can show it. Its ID is a hash of all that follows. The tag covers
    /// the ID, so it covers that too.
    label: Label,
    channel: ChannelId,
    /// The message it answers. What that one said is never sent along, or anyone could make it up.
    replies_to: Option<Tag>,
    /// Whom the text names. See `show::mention`.
    mentions: Vec<MemberId>,
    /// Makes each ID different.
    salt: [u8; 16],
}

impl Said {
    /// The ID that its text must have.
    fn id(&self) -> [u8; 16] {
        let hash = Sha256::new_with_prefix(b"tetherless/said/0\0")
            .chain_update(self.salt)
            .chain_update(self.channel.0)
            .chain_update(encode(&(&self.replies_to, &self.mentions)))
            .finalize();
        hash[..16].try_into().expect("a hash is longer than that")
    }

    /// Nothing if it was not made by the rules.
    fn check(self) -> Option<Shown> {
        let id = self.id();
        let text = self.label.filter(|text| text.id == id && fits(text))?;
        if self.mentions.len() > MAX_MENTIONS {
            return None;
        }
        // An altered app could call people to a message that does not say why, or list hundreds who
        // would all have to be looked up.
        let mut mentions = named_in(&text.text, &self.mentions);
        mentions.sort();
        mentions.dedup();
        let more = self.replies_to.is_some() || !mentions.is_empty();
        Some(Shown {
            text,
            plain: false,
            channel: self.channel,
            partly: false,
            more: more.then(|| encode(&(self.replies_to, mentions))),
        })
    }
}

impl Content {
    /// The text that a person wrote, if it carries one.
    fn text(&self) -> Option<&Text> {
        match self {
            Self::Text(text) | Self::TextAgain { text, .. } => Some(text),
            Self::Said(said) | Self::SaidAgain { said, .. } => said.label.as_ref(),
            _ => None,
        }
    }
}

/// A message for the chat.
struct Shown {
    text: Text,
    /// It was sent as nothing but text, so its channel is the first one.
    plain: bool,
    channel: ChannelId,
    /// There is more to it than this version can show.
    partly: bool,
    /// What it answers and whom it names, if anything. See `More`.
    more: Option<Vec<u8>>,
}

/// What a message answers, and whom it names, as it is saved.
type More = (Option<Tag>, Vec<MemberId>);

fn read_more(saved: Option<Vec<u8>>) -> More {
    let more = saved.and_then(|bytes| postcard::from_bytes(&bytes).ok());
    more.unwrap_or_default()
}

/// Whether a message is for `me`. `channel` is where it is shown.
fn for_me(
    db: &Connection,
    me: MemberId,
    message: &Shown,
    channel: &ChannelId,
) -> Result<i64, Error> {
    let (answers, mentions) = read_more(message.more.clone());
    if let Some(tag) = answers {
        let ours = "SELECT 1 FROM messages WHERE tag = ?1 AND author = ?2 AND channel = ?3";
        let mut ours = db.prepare_cached(ours)?;
        if ours.exists(params![tag.0, me.0, channel.0])? {
            return Ok(ANSWERS_ME);
        }
    }
    Ok(if mentions.contains(&me) { NAMES_ME } else { 0 })
}

/// What `for_me` is in the database.
const NAMES_ME: i64 = 1;
const ANSWERS_ME: i64 = 2;

impl Shown {
    fn tag(&self, author: MemberId) -> Tag {
        match self.plain {
            true => self.text.tag(author),
            false => self.text.tag_in(self.channel, author),
        }
    }
}

/// How many channels that we have never heard of one person can write in. Only a split makes an honest
/// app do that. Anyone can make them up, and each takes work to delete again.
const MAX_UNKNOWN_CHANNELS: i64 = 50;

/// How much we keep from one person that only a newer version of the app understands. Enough for
/// tens of thousands of ordinary messages.
const MAX_NEWER: usize = 8 * 1024 * 1024;

const CONTENT_VERSION: u8 = 1;
const KINDS: u8 = 8;

/// How each kind of text message starts, before its ID. The queries below look for `x'0100'` and
/// `x'010601'`.
const TEXT_STARTS: [&[u8]; 2] = [&[CONTENT_VERSION, 0], &[CONTENT_VERSION, 6, 1]];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unusable {
    /// A newer version of the app may understand it, so it must not be lost or confirmed.
    Newer,
    /// No version would ever write this.
    Invalid,
}

/// What apps show for content that they do not understand. It has its place in the chat like any
/// other text. `None` if there is nothing to show, as with a request between apps.
type Label = Option<Text>;

/// Reads only the label and the channel. Whatever follows is for newer versions.
fn label(bytes: &[u8]) -> Option<Shown> {
    let (label, rest) = postcard::take_from_bytes::<Label>(bytes.get(2..)?).ok()?;
    let channel = postcard::take_from_bytes(rest).map(|(channel, _)| channel);
    Some(Shown {
        text: label.filter(fits)?,
        plain: false,
        channel: channel.unwrap_or(ChannelId::GENERAL),
        partly: true,
        more: None,
    })
}

/// The app draws a # in front of every channel, so many people will type one too.
fn tidy_name(name: &str) -> &str {
    name.trim_start_matches(|c: char| c == '#' || c.is_whitespace())
        .trim_end()
}

fn check_name(name: &str) -> Result<(), Error> {
    match is_channel_name(name) {
        true => Ok(()),
        false => Err(Denied::BadChannelName.into()),
    }
}

fn fits(text: &Text) -> bool {
    text.text.len() <= MAX_TEXT && text.after.len() <= MAX_AFTER
}

fn pack(content: &Content) -> Vec<u8> {
    let mut out = vec![CONTENT_VERSION];
    out.extend(encode(content));
    out
}

fn unpack(bytes: &[u8]) -> Result<Content, Unusable> {
    match bytes {
        [CONTENT_VERSION, kind, ..] if *kind < KINDS => {}
        [CONTENT_VERSION, _, ..] => return Err(Unusable::Newer),
        [version, ..] if *version > CONTENT_VERSION => return Err(Unusable::Newer),
        _ => return Err(Unusable::Invalid),
    }
    // Anything left over would have been ignored without a word.
    match postcard::take_from_bytes(&bytes[1..]) {
        Ok((content, [])) => Ok(content),
        _ => Err(Unusable::Invalid),
    }
}

/// Lets the fuzz tests reach the parser for what is inside a post. Returns it encoded again, if it
/// was valid.
#[doc(hidden)]
pub fn reencode_content(bytes: &[u8]) -> Option<Vec<u8>> {
    unpack(bytes).ok().map(|c| pack(&c))
}

/// An invite of ours that nobody has used yet. What it says is not kept, so it cannot be shown again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unused {
    pub fingerprint: [u8; 32],
    /// Tells the ones in the list apart. Used again once they are gone.
    pub number: i64,
    /// Seconds since 1970.
    pub expires: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A relay accepted us for the first time since starting.
    Online,
    Message(Message),
    /// Some of our own messages reached someone, turned out not to have, or are being sent again.
    StatusChanged,
    Joined,
    Removed,
    /// Everything from the group we were removed from is gone. See `Engine::delete_group`.
    Deleted,
    MembersChanged,
    /// This person sent something that only a newer version of the app understands. Reported for the
    /// first one.
    NeedsUpdate(MemberId),
    /// This person changed the group in a way that only a newer version of the app understands. See
    /// `Engine::cannot_follow`.
    CannotFollow(MemberId),
    /// We cannot connect to this person, because our apps connect in different ways. One of us needs
    /// an update. Reported once.
    CannotConnect(MemberId),
    /// Nobody in the group has answered for so long that we may have been removed from it. Reported
    /// once.
    HeardNobody,
    /// Old messages or keys could not be deleted. Reported once, and it keeps trying.
    CleanupFailed,
    /// Nothing can be sent, because it could not be recorded on this device first. Reported once,
    /// and it keeps trying.
    CannotSend,
    /// A change we made was stopped, because the member list and the encryption did not match.
    /// Reported once. See `Engine::wrong_members`.
    WrongMembers,
    /// Our keys are for other people than the log lists, so we wait for fresh ones. Reported once. See
    /// `Engine::has_wrong_keys`.
    WrongKeys,
    /// This copy of the profile does nothing more, because another one takes its place. See
    /// `Engine::stopped`.
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// Tells it apart from every other message on this device, and never changes. Other devices use
    /// other numbers.
    pub number: i64,
    pub channel: ChannelId,
    pub author: MemberId,
    /// When it was written, by its author's clock. That can be wrong.
    pub sent: u64,
    /// When it reached this device.
    pub arrived: u64,
    /// It went above messages that were already here.
    pub late: bool,
    pub text: String,
    /// For our own messages: someone else's app says it stored a copy, so we can go offline.
    pub held: bool,
    /// For our own messages: nobody has stored a copy yet, and we go on sending it.
    pub carried: bool,
    /// There is more to it, which only a newer version of the app can show.
    pub partly: bool,
    /// Whom its text names.
    pub mentions: Vec<MemberId>,
    pub answers: Option<Answered>,
    /// Whether someone else meant it for us.
    pub for_me: Option<ForMe>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForMe {
    Names,
    Answers,
}

impl ForMe {
    fn read(saved: i64) -> Option<Self> {
        match saved {
            NAMES_ME => Some(Self::Names),
            ANSWERS_ME => Some(Self::Answers),
            _ => None,
        }
    }
}

/// The message that another one answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answered {
    /// It is from before we joined, still on its way, or made up.
    Missing,
    /// As we have it ourselves.
    Here {
        number: i64,
        author: MemberId,
        /// Only the start of it.
        text: String,
        mentions: Vec<MemberId>,
    },
}

fn answered(db: &Connection, channel: ChannelId, tag: Tag) -> Result<Answered, Error> {
    let find = "SELECT seq, author, substr(text, 1, ?3), more FROM messages
                WHERE tag = ?1 AND channel = ?2";
    let found = db
        .prepare_cached(find)?
        .query_row(params![tag.0, channel.0, QUOTED as i64], |r| {
            Ok(Answered::Here {
                number: r.get(0)?,
                author: MemberId(r.get(1)?),
                text: r.get(2)?,
                mentions: read_more(r.get(3)?).1,
            })
        })
        .optional()?;
    Ok(found.unwrap_or(Answered::Missing))
}

/// A channel that was deleted, and can still be brought back with its messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deleted {
    pub id: ChannelId,
    pub name: String,
    /// When its messages may be deleted from this device, in seconds since 1970.
    pub until: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub member: MemberId,
    pub endpoint: [u8; 32],
    pub relay: String,
}

/// Which steps each person may see, and the size and tip of the log that is true for.
type Visible = (
    Option<(usize, HeaderId)>,
    BTreeMap<MemberId, BTreeSet<HeaderId>>,
);

/// Part of the chat, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub messages: Vec<Message>,
    /// Whether there are more before these.
    pub older: bool,
    /// Whether there are more after these.
    pub newer: bool,
}

/// Messages from others that the person has not read yet. Late ones are not among them, since they
/// have a notice of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct News {
    /// The number of the first one in the chat.
    pub first: i64,
    /// The number of the last one to arrive.
    pub last: i64,
    /// How many are further down than the message that was asked about.
    pub below: u64,
    pub count: u64,
}

/// Late messages that the person has not been shown yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Late {
    pub count: u64,
    /// The number of the one furthest up.
    pub first: i64,
    /// The number of the last one that came.
    pub last: i64,
}

/// Someone asked for one of our posts, because they could not read it.
struct Request {
    row: i64,
    post: PostId,
    to: MemberId,
    message: Vec<u8>,
    step: HeaderId,
    lacking: bool,
}

pub struct Engine {
    db: Connection,
    me: Identity,
    check: Verifier,
    log: Option<Log>,
    group: Option<Group>,
    /// The step our MLS group is at.
    position: Option<HeaderId>,
    address: Option<([u8; 32], String)>,
    /// The post in which we last told everyone our address.
    announced: Option<PostId>,
    /// The version of the log for which we last looked at who knows our address.
    address_checked: Option<(usize, HeaderId, bool)>,
    /// How often we moved to a new address since starting.
    renewed: u64,
    /// When we next go back to an old address for a moment.
    go_back_at: Option<u64>,
    /// How many addresses of each member we took, and since when.
    moves: BTreeMap<MemberId, (u64, u32)>,
    /// The same for names.
    renames: BTreeMap<MemberId, (u64, u32)>,
    /// The same for pictures.
    new_pictures: BTreeMap<MemberId, (u64, u32)>,
    /// When to ask again for names and pictures that came too fast.
    left_out_until: Option<u64>,
    /// How often we corrected our own, and when we last did.
    corrected: (u32, u64),
    /// Steps whose encrypted half did not work. Not retried until restart.
    broken: BTreeSet<HeaderId>,
    rejoins: BTreeMap<MemberId, Asked>,
    asking: Backoff,
    looking_far: Backoff,
    /// Whose messages we have found by looking far ahead since starting.
    found_far: BTreeSet<MemberId>,
    adding_back: BTreeMap<MemberId, Backoff>,
    /// Whose limits made us turn posts away. `None` is the one for posts we cannot read.
    refused: BTreeSet<Option<MemberId>>,
    /// Who we last sent something again for, so that everyone gets a turn.
    last_answered: MemberId,
    /// Set if there is more to send again now.
    answering: bool,
    /// Set when peers should compare lists with us again.
    compare_again: bool,
    outbox: Vec<Item>,
    events: Vec<Event>,
    /// The mark outside the profile folder, and what we last wrote there.
    mark: Mark,
    marked: Cell<u64>,
    timings: Timings,
    /// Set while this profile is an older copy of itself, to the mark it was behind.
    old_copy: Option<u64>,
    #[doc(hidden)]
    pub clock_offset: u64,
    /// Whether we have been on a relay for long enough that anyone who is there would have answered.
    pub listening: bool,
    /// Posts and steps that used a key someone had already used. Tests check it stays empty.
    #[doc(hidden)]
    pub reused_keys: BTreeSet<[u8; 32]>,
    /// Set while nothing can be sent, once we have said so.
    said_cannot_send: bool,
    /// Something that arrived could not be saved, and nothing has been since.
    cannot_keep: bool,
    /// Set since a change of ours would have left the encryption with other members than the log.
    wrong_members: bool,
    /// See `has_wrong_keys`. Only counts while `old_copy` is set.
    wrong_keys: bool,
    /// When to repair the group again after that.
    repairing: Backoff,
    /// Set if undoing a failed change failed too, so memory may not match the disk.
    out_of_step: bool,
    /// Set until what an older version kept for us has been read. A full disk can prevent that.
    newer_unread: bool,
    /// The group we were asked to join was made by a newer version, so we cannot read even its
    /// start.
    newer_group: bool,
    /// When we last asked to join.
    asked_to_join: Option<Instant>,
    /// The last message there was when this opened. Older profiles do not say what has been read, so
    /// everything up to this counts as read until that is saved.
    had: i64,
    /// Which steps people who are not members may see, for one version of the log.
    visible: RefCell<Visible>,
    leaving: Leaving,
    /// The version of the log whose channels we last noted.
    channels_noted: Option<HeaderId>,
    /// The same for where messages are shown.
    channels_sorted: Option<(usize, HeaderId)>,
    /// What is missing from when we were away. See `missed`.
    missed: RefCell<away::Missed>,
    /// Who has not been online for months.
    quiet: Vec<MemberId>,
    /// Our messages up to this number were looked at by `send_waiting` in this round.
    waiting_from: i64,
    /// Tests set this so that undoing a failed change fails too.
    #[doc(hidden)]
    pub undo_fails: bool,
    /// Which copy of the profile this is, and whether it was locked because another takes its place.
    copy: moving::Copy,
    /// Whether we have said that this copy has stopped.
    said_stopped: bool,
    _held: Held,
}

/// Someone who waits to be added back.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    rejoin: Rejoin,
    /// Set if they moved to another copy of their profile.
    moved: Option<Moved>,
}

impl Asked {
    fn member(&self) -> MemberId {
        self.rejoin.member()
    }

    fn tip(&self) -> HeaderId {
        self.rejoin.request.tip
    }

    fn change(&self) -> Change {
        let request = self.rejoin.request.clone();
        match self.moved {
            None => Change::AddBack(request),
            Some(moved) => Change::Move(request, moved),
        }
    }

    fn item(&self) -> Item {
        match self.moved {
            None => Item::Rejoin(self.rejoin.clone()),
            Some(moved) => Item::Move(self.rejoin.clone(), moved),
        }
    }
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("me", &self.me)
            .finish_non_exhaustive()
    }
}

fn meta(db: &Connection, name: &str) -> Result<Option<Vec<u8>>, Error> {
    Ok(db
        .query_row("SELECT value FROM meta WHERE name = ?1", [name], |r| {
            r.get(0)
        })
        .optional()?)
}

fn set_meta(db: &Connection, name: &str, value: &[u8]) -> Result<(), Error> {
    db.execute(
        "INSERT OR REPLACE INTO meta VALUES (?1, ?2)",
        params![name, value],
    )?;
    Ok(())
}

fn meta_number(db: &Connection, name: &str) -> Result<Option<u64>, Error> {
    let bytes = meta(db, name)?.map(|b| b.try_into().map_err(|_| Error::Damaged));
    Ok(bytes.transpose()?.map(u64::from_le_bytes))
}

/// How many things we have encrypted for the group, plus a random start that hides the number.
const ENCRYPTED: &str = "encrypted";
const OLD_COPY: &str = "old_copy";
/// Set beside that if it is not an older copy, but has keys for other people than the log lists.
const WRONG_KEYS: &str = "wrong_keys";
/// Present while we may have messages that only a losing version of the group was sent. Empty until
/// `forget_losing_confirmations` has run.
const RESEND: &str = "resend";
/// The address we last told everyone, as we said it.
const ANNOUNCED: &str = "announced";
/// The secret of our endpoint.
const ENDPOINT: &str = "endpoint";
/// The one before, which still answers until another member has the new one.
const OLD_ENDPOINT: &str = "old_endpoint";
/// The steps we told our address at. Everyone who was in the group at one of these or later may know
/// it, on any version. Missing if an older version of the app told people, or this is an old copy.
const TOLD_AT: &str = "told_at";
/// How many earlier addresses of each person are kept.
const EARLIER_ADDRESSES: i64 = 8;
/// How long and how often we tell someone that we removed them. They could tell from each call that
/// reaches them that we are online, so there are only a few of those. They see nothing of the others.
const TELL_FOR: u64 = 14 * 24 * 60 * 60;
const MAX_KNOCKS: i64 = 20;
const FIRST_KNOCK: u64 = 60;
/// The time until the next try if they are not there, in seconds. Their PC may not be on for long.
const TRY_AGAIN: Range<u64> = 4 * 60..8 * 60;
/// The same after a call that reached them.
const KNOCK_AGAIN: Range<u64> = 45 * 60..75 * 60;
/// When to go back to an old address for a moment, after starting and after the last time.
const GO_BACK_FIRST: Range<u64> = 60..10 * 60;
const GO_BACK_AGAIN: Range<u64> = 60 * 60..2 * 60 * 60;
/// How many new addresses of one member we take in an hour. Everyone keeps and passes on each.
const MAX_MOVES: u32 = 120;
/// The same for names.
const MAX_RENAMES: u32 = 30;
/// What we want to be called, and when we chose that. We stay the same person in the next group.
const MY_NAME: &str = "my_name";
/// Only there if this was once an old copy of the profile. How many names from others may still give way
/// to the one we chose since then. They can have a later date if our clock was ahead before.
const KEEP_MY_NAME: &str = "keep_my_name";
/// The step that let us back in after that. A name from then on is one that we really chose later.
const BACK_AT: &str = "back_at";
/// How often we correct our address at once if someone has a later one from us, and how long we then
/// wait, which doubles each time. Two copies of one profile would otherwise go on for ever.
const CORRECTIONS: u32 = 3;
const CORRECT_AGAIN: u64 = 5 * 60;
/// How long we do that for someone who has not been seen since our address changed.
const GO_BACK_FOR: u64 = 30 * 24 * 60 * 60;
/// When we last looked for posts to ask for again.
const ASKED_AGAIN: &str = "asked_again";
/// When we first noticed dates later than now.
const CLOCK_BACK: &str = "clock_back";
/// The latest time we have seen that we trust. See `trusted`.
const LATEST: &str = "latest";
/// There while the clocks of others say that ours is wrong.
const CLOCK_DENIED: &str = "clock_denied";
/// On how many days we could have heard that our clock is wrong, since it was first far off.
const CLOCK_WAIT: &str = "clock_wait";
/// When we were last connected to another member.
const HEARD: &str = "heard";
/// Takes up space for a moment, to see if there is any.
const ROOM: &str = "room";
/// On how many days since then we could have heard from someone, and when the last of them was.
const QUIET: &str = "quiet";
/// How many that has to be.
const QUIET_DAYS: u64 = 3;
/// How long without that until it is likely that we were removed and nobody could tell us.
const NOBODY_FOR: u64 = 7 * 24 * 60 * 60;
/// How often that is saved.
const HEARD_AGAIN: u64 = 60 * 60;
/// When the invite we last used was made.
const INVITED: &str = "invited";
/// What the version that last read what was kept for later could understand.
const UNDERSTOOD: &str = "understood";
/// The person has read every message in the first channel up to this number. It never leaves this
/// device. See `read_mark` for the other channels.
const READ_TO: &str = "read";
/// What the person chose in the app's settings, as the app wrote it. Never sent.
const SETTINGS: &str = "settings";

/// Which emoji they used last and their skin tone, as the app wrote it. It goes with the group, since
/// it says a little about what they wrote there. Never sent.
const EMOJI: &str = "emoji";

/// Where the app's window was left. Only the app knows what is in it.
const PLACE: &str = "place";

/// How many unused invites were cancelled because the group changed, until the person knows.
const CANCELLED: &str = "cancelled";
/// When we learned that we were removed from the group, for as long as we are out of it.
const REMOVED: &str = "removed";
/// How long what we have from a group is kept after that. The removal may be undone, or have been a
/// bad admin's.
const KEEP_AFTER_REMOVAL: u64 = 7 * 24 * 60 * 60;
/// How much longer it is kept if we cannot tell whether we were let back in since.
const KEEP_IF_UNSURE: u64 = 7 * 24 * 60 * 60;
/// How long the messages of a deleted channel are kept, so it can be brought back.
const KEEP_DELETED: u64 = 7 * 24 * 60 * 60;
/// Someone may be coming back with a new invite right now, and needs what we have for that.
const JOINING: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// The step that let us in, if we had been a member before and deleted what we had from then.
const STARTED_AT: &str = "started_at";
/// What is not about a group, or stops us from using a key or a message number twice, or others from taking
/// our next address for an old one. Everything else
/// goes when a group is deleted, so what is added later does too, unless it is named here.
const NOT_GROUP: [&str; 19] = [
    away::GAVE_UP,
    "identity",
    ENCRYPTED,
    OLD_COPY,
    LATEST,
    CLOCK_BACK,
    CLOCK_DENIED,
    CLOCK_WAIT,
    UNDERSTOOD,
    READ_TO,
    SETTINGS,
    PLACE,
    ANNOUNCED,
    MY_NAME,
    KEEP_MY_NAME,
    pictures::MINE,
    pictures::KEEP_MINE,
    BACK_AT,
    moving::COPY,
];

/// Where we save that the person has muted a channel. It goes with the group. Never sent.
fn muted_mark(ChannelId(id): ChannelId) -> String {
    let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
    format!("muted:{id}")
}

/// Where we save how far the person has read in a channel.
fn read_mark(channel: ChannelId) -> String {
    match channel {
        ChannelId::GENERAL => READ_TO.into(),
        ChannelId(id) => {
            let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
            format!("{READ_TO}:{id}")
        }
    }
}

/// Must be in the same transaction as the encryption it counts.
fn count_encryption(db: &Connection) -> Result<(), Error> {
    let count = meta_number(db, ENCRYPTED)?.ok_or(Error::Damaged)?;
    set_meta(db, ENCRYPTED, &(count + 1).to_le_bytes())
}

/// From now on, this counts as an old copy, until it is added back with fresh keys.
fn note_old_copy(db: &Connection, marked: u64) -> Result<(), Error> {
    forget_key_packages(db)?;
    db.execute("DELETE FROM meta WHERE name = ?1", [WRONG_KEYS])?;
    set_meta(db, OLD_COPY, &marked.to_le_bytes())?;
    // We may have chosen a later name or picture than the one in here.
    set_meta(db, KEEP_MY_NAME, &0u64.to_le_bytes())?;
    set_meta(db, pictures::KEEP_MINE, &0u64.to_le_bytes())?;
    db.execute("DELETE FROM meta WHERE name = ?1", [BACK_AT])?;
    // People may have learned our address since this copy was made.
    db.execute("DELETE FROM meta WHERE name = ?1", [TOLD_AT])?;
    Ok(())
}

/// Compares the profile with its mark. Returns the mark now, and whether this is an old copy.
fn check_mark(db: &Connection, mark: &Mark) -> Result<(u64, Option<u64>), Error> {
    let count = meta_number(db, ENCRYPTED)?;
    let old_copy = meta_number(db, OLD_COPY)?;
    let mark_now = mark.read()?;
    // If the mark was lost or went back, an old copy still knows what it was behind.
    match (mark_now.max(old_copy), count) {
        (Some(marked), count) if count.is_none_or(|c| c < marked) => {
            if mark_now != Some(marked) {
                mark.write(marked)?;
            }
            // This may be an old copy of an old copy, so compare which mark it was behind.
            if old_copy != Some(marked) {
                let tx = Nested::begin(db)?;
                note_old_copy(&tx, marked)?;
                tx.commit()?;
            }
            Ok((marked, Some(marked)))
        }
        (_, Some(count)) => {
            mark.write(count)?;
            Ok((count, old_copy))
        }
        (_, None) => {
            let mut start = [0; 8];
            getrandom::fill(&mut start).map_err(|_| Error::Random)?;
            // Leaves plenty of room to count up.
            let start = u64::from_le_bytes(start) >> 2;
            set_meta(db, ENCRYPTED, &start.to_le_bytes())?;
            mark.write(start)?;
            Ok((start, None))
        }
    }
}

/// Saves that we now have keys no other copy of this profile has ever had.
fn save_fresh_keys(db: &Connection, old_copy: Option<u64>) -> Result<(), Error> {
    if let Some(marked) = old_copy {
        // Never back. What was counted here may be in the mark already.
        let count = meta_number(db, ENCRYPTED)?.unwrap_or(0).max(marked);
        set_meta(db, ENCRYPTED, &count.to_le_bytes())?;
        db.execute(
            "DELETE FROM meta WHERE name IN (?1, ?2)",
            [OLD_COPY, WRONG_KEYS],
        )?;
        // Others may know a later address that we have no record of, so give the next one a new date
        // even if it is the same as this.
        if let Some(Ok(Content::Presence {
            endpoint, since, ..
        })) = meta(db, ANNOUNCED)?.map(|b| unpack(&b))
        {
            let relay = String::new();
            let unknown = pack(&Content::Presence {
                endpoint,
                relay,
                since,
            });
            set_meta(db, ANNOUNCED, &unknown)?;
        }
    }
    Ok(())
}

/// Names the profile's mark. Made from the secret key, so it says nothing about whose it is.
fn mark_name(me: &Identity) -> String {
    let hash = Sha256::new_with_prefix(b"tetherless/profile-mark/0\0")
        .chain_update(me.to_secret_bytes())
        .finalize();
    hash[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// A group of changes that is saved together or not at all. These can sit inside each other, and
/// nothing reaches the disk until the outermost one is saved.
struct Nested<'a> {
    db: &'a Connection,
    open: bool,
    outermost: bool,
}

impl<'a> Nested<'a> {
    fn begin(db: &'a Connection) -> Result<Self, Error> {
        let outermost = db.is_autocommit();
        db.execute_batch("SAVEPOINT nested")?;
        Ok(Self {
            db,
            open: true,
            outermost,
        })
    }

    fn commit(mut self) -> rusqlite::Result<()> {
        self.db.execute_batch("RELEASE nested")?;
        self.open = false;
        Ok(())
    }
}

impl std::ops::Deref for Nested<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.db
    }
}

impl Drop for Nested<'_> {
    fn drop(&mut self) {
        if self.open {
            // Releasing the outermost one is a save, which fails again if the disk is full. That
            // would leave it open, and later saves would be lost on exit.
            let undo = match self.outermost {
                true => "ROLLBACK",
                false => "ROLLBACK TO nested; RELEASE nested",
            };
            // Fails only if SQLite has already undone everything.
            let _ = self.db.execute_batch(undo);
        }
    }
}

fn load_log(db: &Connection, check: &Verifier) -> Result<Option<Log>, Error> {
    let steps: Vec<Vec<u8>> = db
        .prepare("SELECT signed FROM steps ORDER BY seq")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut log = None;
    for signed in steps {
        let signed = SignedHeader::decode(&signed).ok_or(Error::Damaged)?;
        match &mut log {
            None => log = Some(Log::new(signed, check).map_err(|_| Error::Damaged)?),
            Some(l) => l.restore(signed, check).map_err(|_| Error::Damaged)?,
        }
    }
    if let Some(log) = &mut log {
        let mut kept = db.prepare(
            "SELECT signed, length(signed) + coalesce(length(payload), 0) FROM later_steps
             ORDER BY seq",
        )?;
        let mut kept = kept.query([])?;
        while let Some(row) = kept.next()? {
            // `read_later` deals with any that we can read by now, or that turn out to be wrong.
            if let Some(Step::Later(later)) = read_step(Some(log), &row.get::<_, Vec<u8>>(0)?) {
                let _ = log.restore_later(&later, row.get::<_, i64>(1)? as usize);
            }
        }
    }
    Ok(log)
}

/// Reads a step. We cannot follow one that builds on something we cannot read, whatever it says.
fn read_step(log: Option<&Log>, bytes: &[u8]) -> Option<Step> {
    let after_later = |s: &SignedHeader| {
        let known = s.header.parent.zip(log);
        known.is_some_and(|(parent, log)| log.has_later(parent))
    };
    Some(match Step::read(bytes)? {
        Step::Known(signed) if after_later(&signed) => Step::Later(signed.into()),
        step => step,
    })
}

fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    postcard::to_allocvec(value).expect("our own types always encode")
}

fn post_id(step: HeaderId, body: &[u8]) -> PostId {
    let hash = Sha256::new_with_prefix(b"tetherless/post/0\0")
        .chain_update(step.0)
        .chain_update(body);
    PostId(hash.finalize().into())
}

fn mls(db: &Connection) -> Result<Mls<MlsStorage<'_>>, Error> {
    Ok(Mls::new(mls_storage(db))?)
}

fn save_step(
    db: &Connection,
    id: HeaderId,
    signed: &[u8],
    payload: Option<&[u8]>,
) -> Result<(), Error> {
    db.execute(
        "INSERT INTO steps (id, signed, payload) VALUES (?1, ?2, ?3)",
        params![id.0, signed, payload],
    )?;
    Ok(())
}

/// Notes that an epoch has just been replaced.
fn epoch_ended(db: &Connection, now: u64) -> Result<(), Error> {
    db.execute("INSERT INTO epochs (ended) VALUES (?1)", [now as i64])?;
    Ok(())
}

/// How many posts we keep from someone since a given time.
fn count_from(db: &Connection, author: MemberId, since: u64) -> Result<u64, Error> {
    let count: i64 = db.query_row(
        "SELECT count(*) FROM posts WHERE author = ?1 AND received >= ?2",
        params![author.0, since as i64],
        |r| r.get(0),
    )?;
    Ok(count as u64)
}

/// The same for posts we cannot read, or were never meant to.
fn count_unknown(db: &Connection, ours: bool, since: u64) -> Result<u64, Error> {
    // A post we have read without an author is from an older version.
    let count: i64 = db.query_row(
        "SELECT count(*) FROM posts WHERE author IS NULL AND received >= ?1
         AND state != ?2 AND (state != ?3) = ?4",
        params![since as i64, READ, NOT_OURS, ours],
        |r| r.get(0),
    )?;
    Ok(count as u64)
}

/// Deletes the keys of epochs that were replaced too long ago, or too many epochs ago.
fn forget_old_keys(db: &Connection, group: &mut Group, now: u64) -> Result<(), Error> {
    let limit = now.saturating_sub(KEEP_EPOCHS.as_secs()) as i64;
    db.execute("DELETE FROM epochs WHERE ended < ?1", [limit])?;
    let keep: u32 = db.query_row("SELECT count(*) FROM epochs", [], |r| r.get(0))?;
    Ok(group.keep_past_epochs(&mls(db)?, keep.min(MAX_PAST_EPOCHS) as usize)?)
}

/// Someone who was removed may still have an invite, and could use it as a new person. Must be in the
/// same transaction as the step that removes them, so that only invites from before it are cancelled.
fn cancel_invites(db: &Connection, now: u64) -> Result<(), Error> {
    let count = "SELECT count(*) FROM invites WHERE expires > ?1";
    let unused: i64 = db.query_row(count, [now as i64], |r| r.get(0))?;
    db.execute("DELETE FROM invites", [])?;
    if unused > 0 {
        let before = meta_number(db, CANCELLED)?.unwrap_or(0);
        set_meta(db, CANCELLED, &(before + unused as u64).to_le_bytes())?;
    }
    Ok(())
}

fn save_position(db: &Connection, step: HeaderId, group: &Group) -> Result<(), Error> {
    set_meta(db, "position", &step.0)?;
    set_meta(db, "group", group.id())
}

/// Notes whether we still need a post, now that its author says what else carried its message.
/// Anyone could claim to be the author, so this only changes what we tell that person.
fn note_copies(
    db: &Connection,
    author: MemberId,
    post: PostId,
    all: &[PostId],
    now: u64,
) -> Result<(), Error> {
    let mut have = false;
    for copy in all.iter().take(MAX_COPIES) {
        let read = "SELECT EXISTS (SELECT 1 FROM posts WHERE id = ?1 AND state = ?2)";
        have |= db.query_row(read, params![copy.0, READ], |r| r.get::<_, bool>(0))?;
    }
    // It may arrive before the post itself. The two kinds have separate limits, so answers cannot
    // crowd out what we still lack.
    let needed = "SELECT NOT EXISTS (SELECT 1 FROM posts WHERE id = ?1 AND state IN (?2, ?3))
                 AND (EXISTS (SELECT 1 FROM answered WHERE post = ?1 AND author = ?4)
                 OR (SELECT count(*) FROM answered WHERE author = ?4 AND lacking = ?5) < ?6)";
    let limit = MAX_CLAIMS as i64;
    if !db.query_row(
        needed,
        params![post.0, READ, NOT_OURS, author.0, !have, limit],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    if !have {
        // Say so soon, but only once, so nobody can keep us asking.
        db.execute(
            "UPDATE posts SET state = ?1 WHERE id = ?2 AND state = ?3
             AND NOT EXISTS (SELECT 1 FROM answered WHERE post = ?2 AND author = ?4)",
            params![ASK_ONCE_MORE, post.0, REQUESTED, author.0],
        )?;
    }
    db.execute(
        "INSERT INTO answered (post, author, received, lacking) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT DO UPDATE SET lacking = min(lacking, excluded.lacking)",
        params![post.0, author.0, now as i64, !have],
    )?;
    Ok(())
}

/// Saves a message in its place, and marks those it moved up as late. The person is told about the
/// ones they have not read, since those are no longer where new messages are.
fn add_message(
    db: &Connection,
    me: MemberId,
    author: MemberId,
    message: &Shown,
    channel: &ChannelId,
    now: u64,
) -> Result<Option<Added>, Error> {
    let tag = message.tag(author);
    let Shown {
        text, partly, more, ..
    } = message;
    let known = db
        .prepare_cached("SELECT 1 FROM channels WHERE id = ?1")?
        .exists([channel.0])?;
    if !known {
        let theirs = "SELECT count(*) FROM channels WHERE unknown = ?1";
        let theirs: i64 = db
            .prepare_cached(theirs)?
            .query_row([author.0], |r| r.get(0))?;
        if theirs >= MAX_UNKNOWN_CHANNELS {
            return Ok(None);
        }
        // Until we hear that there is such a channel, it is treated like a deleted one, and so are
        // its messages. See `note_channels`.
        db.prepare_cached("INSERT INTO channels VALUES (?1, '', ?2, ?3)")?
            .execute(params![channel.0, now as i64, author.0])?;
    }
    let Some(added) = order::add(db, *channel, author, text, tag, now)? else {
        return Ok(None);
    };
    if *partly || more.is_some() {
        db.prepare_cached(
            "UPDATE messages SET partly = ?2, more = ?3, for_me = ?4 WHERE seq = ?1",
        )?
        .execute(params![
            added.number,
            partly,
            more,
            match author == me {
                true => 0,
                false => for_me(db, me, message, channel)?,
            }
        ])?;
    }
    if *channel != message.channel {
        db.prepare_cached("INSERT OR REPLACE INTO moved VALUES (?1, ?2)")?
            .execute([&tag.0[..], &message.channel.0])?;
    }
    let read = meta_number(db, &read_mark(*channel))?.unwrap_or(0) as i64;
    for number in &added.moved {
        db.execute(
            "UPDATE messages SET late = iif(seq > ?2, 1, 2)
             WHERE seq = ?1 AND late = 0 AND author != ?3",
            params![number, read, me.0],
        )?;
    }
    Ok(Some(added))
}

/// Where messages in this channel are shown. That is the first one if there is no such channel, because
/// it was only ever made on a version of the group that lost. See `sort_by_channel`.
fn shown_in(db: &Connection, channel: ChannelId) -> Result<ChannelId, Error> {
    let real = db
        .prepare_cached("SELECT 1 FROM real_channels WHERE id = ?1")?
        .exists([channel.0])?;
    Ok(if real { channel } else { ChannelId::GENERAL })
}

/// Whether we had this message and deleted it with the chat. It can come again once we are back, if
/// somebody else in the group still needs it.
fn was_deleted(db: &Connection, author: MemberId, message: &Shown) -> Result<bool, Error> {
    // The second is for a label from before there were channels. See `take_out_old`.
    Ok(db
        .prepare_cached("SELECT 1 FROM deleted WHERE tag IN (?1, ?2)")?
        .exists([message.tag(author).0, message.text.tag(author).0])?)
}

/// Adds a message from someone to the chat. Returns it if it is new to us.
fn show(
    db: &Connection,
    me: MemberId,
    author: MemberId,
    message: Shown,
    now: u64,
) -> Result<Option<Message>, Error> {
    if was_deleted(db, author, &message)? {
        return Ok(None);
    }
    let channel = shown_in(db, message.channel)?;
    if let Some(arrived) = take_out_old(db, author, &message)? {
        add_message(db, me, author, &message, &channel, arrived)?;
        return Ok(None);
    }
    let Some(added) = add_message(db, me, author, &message, &channel, now)? else {
        complete(db, me, author, &message)?;
        return Ok(None);
    };
    let for_me = match author == me {
        true => None,
        false => ForMe::read(for_me(db, me, &message, &channel)?),
    };
    let (answers, mentions) = read_more(message.more);
    let answers = answers.map(|tag| answered(db, channel, tag));
    Ok(Some(Message {
        number: added.number,
        channel,
        author,
        sent: i64::try_from(message.text.sent).unwrap_or(i64::MAX) as u64,
        arrived: now,
        late: added.late,
        text: message.text.text,
        held: false,
        carried: false,
        partly: message.partly,
        mentions,
        answers: answers.transpose()?,
        for_me,
    }))
}

/// Before an update, only the label of this message could be shown. Now we have read the rest.
fn complete(db: &Connection, me: MemberId, author: MemberId, message: &Shown) -> Result<(), Error> {
    if message.partly && message.more.is_none() {
        return Ok(());
    }
    db.execute(
        "UPDATE messages SET partly = ?2, more = ?3, for_me = ?4
         WHERE tag = ?1 AND partly = 1 AND more IS NULL",
        params![
            message.tag(author).0,
            message.partly,
            message.more,
            match author == me {
                true => 0,
                false => for_me(db, me, message, &shown_in(db, message.channel)?)?,
            }
        ],
    )?;
    Ok(())
}

/// An app from before there were channels showed the label of this message in the only chat there was,
/// under another tag. Returns when that came, once it is gone from there.
fn take_out_old(db: &Connection, author: MemberId, message: &Shown) -> Result<Option<u64>, Error> {
    if message.plain {
        return Ok(None);
    }
    let tag = message.text.tag(author);
    let find = "SELECT 1 FROM messages WHERE tag = ?1 AND partly = 1 AND more IS NULL";
    if !db.prepare_cached(find)?.exists([tag.0])? {
        return Ok(None);
    }
    Ok(order::take_out(db, tag)?)
}

/// Notes that this person has sent again what was in these posts.
fn note_answered(
    db: &Connection,
    author: MemberId,
    replaces: &[PostId],
    now: u64,
) -> Result<(), Error> {
    // Even with no room for more. Otherwise we would go on asking for what we have just read.
    for post in replaces.iter().take(MAX_COPIES) {
        db.execute(
            "UPDATE answered SET lacking = 0 WHERE post = ?1 AND author = ?2",
            params![post.0, author.0],
        )?;
    }
    let noted: i64 = db.query_row(
        "SELECT count(*) FROM answered WHERE author = ?1 AND lacking = 0",
        [author.0],
        |r| r.get(0),
    )?;
    let room = MAX_CLAIMS.saturating_sub(noted as u64) as usize;
    for post in replaces.iter().take(MAX_COPIES.min(room)) {
        db.execute(
            "INSERT INTO answered (post, author, received) SELECT ?1, ?2, ?3
             WHERE NOT EXISTS (SELECT 1 FROM posts WHERE id = ?1 AND state = ?4)
             ON CONFLICT DO NOTHING",
            params![post.0, author.0, now as i64, READ],
        )?;
    }
    Ok(())
}

/// Does what a post says. Returns the message, if it carried one that is new to us.
fn act_on(
    db: &Connection,
    me: MemberId,
    author: MemberId,
    content: Content,
    now: u64,
) -> Result<Option<Message>, Error> {
    let content = match content {
        Content::TextAgain { text, replaces } => {
            note_answered(db, author, &replaces, now)?;
            Content::Text(text)
        }
        Content::SaidAgain { said, replaces } => {
            note_answered(db, author, &replaces, now)?;
            Content::Said(said)
        }
        Content::Missing(posts) => Content::MissingAgain {
            posts,
            answered: Vec::new(),
            lacking: Vec::new(),
        },
        other => other,
    };
    match content {
        Content::Text(text) if fits(&text) => {
            let message = Shown {
                text,
                plain: true,
                channel: ChannelId::GENERAL,
                partly: false,
                more: None,
            };
            return show(db, me, author, message, now);
        }
        Content::Said(said) => {
            let message = said.check();
            return message.map_or(Ok(None), |m| show(db, me, author, m, now));
        }
        Content::Presence {
            endpoint,
            relay,
            since,
        } if is_relay(&relay) => {
            save_address(db, author, &endpoint, &relay, since)?;
        }
        Content::Copies { post, all } => {
            note_copies(db, author, post, &all, now)?;
        }
        Content::MissingAgain {
            posts,
            answered,
            lacking,
        } => {
            let waiting: i64 = db.query_row(
                "SELECT count(*) FROM requests WHERE member = ?1",
                [author.0],
                |r| r.get(0),
            )?;
            // Whoever needs more than that asks again later.
            let room = (MAX_AGAIN as usize).saturating_sub(waiting as usize);
            let ours = |list: Vec<(u16, MemberId)>| -> BTreeSet<usize> {
                let ours = list.into_iter().filter(|(_, who)| *who == me);
                ours.map(|(at, _)| at as usize).collect()
            };
            let (by_us, lacking) = (ours(answered), ours(lacking));
            let posts = posts.iter().enumerate().take(MAX_MISSING);
            let unanswered = posts.filter(|(at, _)| !by_us.contains(at));
            for (at, id) in unanswered.take(room) {
                db.execute(
                    "INSERT INTO requests SELECT ?1, post, ?3 FROM sent WHERE post = ?2
                     ON CONFLICT DO UPDATE SET lacking = max(lacking, excluded.lacking)",
                    params![author.0, id.0, lacking.contains(&at)],
                )?;
            }
        }
        _ => {}
    }
    Ok(None)
}

/// The posts that carried one of our messages, oldest first.
fn copies_of(db: &Connection, message: &[u8]) -> Result<Vec<PostId>, Error> {
    let posts = db
        .prepare_cached(
            "SELECT post FROM sent
             WHERE substr(message, 1, 18) = substr(?1, 1, 18) AND message = ?1
             ORDER BY rowid LIMIT ?2",
        )?
        .query_map(params![message, MAX_COPIES as i64], |r| {
            r.get(0).map(PostId)
        })?
        .collect::<Result<_, _>>()?;
    Ok(posts)
}

/// Adds which posts already carried this text, so whoever could not read those can tell that this
/// answers their request.
fn naming_copies(db: &Connection, content: &[u8]) -> Result<Vec<u8>, Error> {
    let replaces = |content| -> Result<_, Error> {
        let replaces = copies_of(db, content)?;
        Ok(Some(replaces).filter(|r| !r.is_empty()))
    };
    Ok(match unpack(content) {
        Ok(Content::Text(text)) => match replaces(content)? {
            Some(replaces) => pack(&Content::TextAgain { text, replaces }),
            None => content.to_vec(),
        },
        Ok(Content::Said(said)) => match replaces(content)? {
            Some(replaces) => pack(&Content::SaidAgain { said, replaces }),
            None => content.to_vec(),
        },
        _ => content.to_vec(),
    })
}

/// Shows what was written in channels that were lost in a split in the first one, or it would be hidden
/// and then deleted. If one of them is made after all, its messages go back to it. So where each
/// message is shown depends only on the log, and is the same for everyone. Returns whether any moved.
fn sort_by_channel(db: &Connection, me: MemberId, log: &Log) -> Result<bool, Error> {
    let list = |sql: &str| -> Result<BTreeSet<ChannelId>, Error> {
        let mut find = db.prepare_cached(sql)?;
        let found = find.query_map([], |r| r.get(0).map(ChannelId))?;
        Ok(found.collect::<Result<_, _>>()?)
    };
    let real = log.real_channels();
    let known = list("SELECT id FROM real_channels")?;
    for channel in real.difference(&known) {
        db.execute("INSERT INTO real_channels VALUES (?1)", [channel.0])?;
    }
    for channel in known.difference(real) {
        db.execute("DELETE FROM real_channels WHERE id = ?1", [channel.0])?;
    }
    let mut any = false;
    // Every channel that a message is in is listed here.
    for channel in list("SELECT id FROM channels")?.difference(real) {
        let here = "SELECT tag FROM messages WHERE channel = ?1";
        let here: Vec<Tag> = db
            .prepare_cached(here)?
            .query_map([channel.0], |r| r.get(0).map(Tag))?
            .collect::<Result<_, _>>()?;
        for tag in &here {
            let moved = "INSERT OR REPLACE INTO moved VALUES (?1, ?2)";
            db.prepare_cached(moved)?
                .execute([&tag.0[..], &channel.0])?;
        }
        any |= move_messages(db, me, &here, *channel, ChannelId::GENERAL)?;
    }
    for channel in list("SELECT DISTINCT channel FROM moved")?.intersection(real) {
        let tags: Vec<Tag> = db
            .prepare_cached("DELETE FROM moved WHERE channel = ?1 RETURNING tag")?
            .query_map([channel.0], |r| r.get(0).map(Tag))?
            .collect::<Result<_, _>>()?;
        // As `add_message` does, since this may be before `note_channels`.
        db.execute(
            "INSERT OR IGNORE INTO channels VALUES (?1, '', NULL, NULL)",
            [channel.0],
        )?;
        any |= move_messages(db, me, &tags, ChannelId::GENERAL, *channel)?;
    }
    Ok(any)
}

fn move_messages(
    db: &Connection,
    me: MemberId,
    tags: &[Tag],
    from: ChannelId,
    to: ChannelId,
) -> Result<bool, Error> {
    // How far they have read differs between the two, so each says for itself whether it is new.
    let read = meta_number(db, &read_mark(from))?.unwrap_or(0) as i64;
    for tag in tags {
        db.prepare_cached(
            "UPDATE messages SET late = iif(seq > ?2, 1, 2)
             WHERE tag = ?1 AND late = 0 AND author != ?3",
        )?
        .execute(params![tag.0, read, me.0])?;
    }
    order::move_all(db, tags, from, to)?;
    Ok(!tags.is_empty())
}

/// Encrypts and stores one post of our own.
fn write_post(
    db: &Connection,
    me: &Identity,
    group: &mut Group,
    step: HeaderId,
    content: &[u8],
    now: u64,
) -> Result<Item, Error> {
    count_encryption(db)?;
    let body = group.encrypt(&mls(db)?, me, step, &naming_copies(db, content)?)?;
    let id = post_id(step, &body);
    db.execute(
        "INSERT INTO posts (id, step, body, received, state, author)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id.0, step.0, body, now as i64, READ, me.id().0],
    )?;
    db.execute(
        "INSERT INTO sent VALUES (?1, ?2, ?3)",
        params![id.0, content, step.0],
    )?;
    Ok(Item::Post { step, body })
}

impl Engine {
    /// Opens a profile. Fails if it, or a copy of it, is already open.
    pub fn open(folder: &Path, passphrase: Option<&str>) -> Result<Self, Error> {
        Self::open_with(folder, passphrase, Marks::system()?)
    }

    /// Tests keep their marks in a folder, so they leave nothing behind in the registry.
    pub fn open_with(folder: &Path, passphrase: Option<&str>, marks: Marks) -> Result<Self, Error> {
        Self::open_profile(&Profile::claim(folder)?, passphrase, marks)
    }

    /// The same, but never waits for the disk, not even while making the profile. A power cut could
    /// then damage it, so the real app is built without this.
    #[cfg(feature = "test-disk")]
    pub fn open_without_waiting(
        folder: &Path,
        passphrase: Option<&str>,
        marks: Marks,
    ) -> Result<Self, Error> {
        let profile = Profile::claim(folder)?.never_wait_for_the_disk();
        let engine = Self::open_profile(&profile, passphrase, marks)?;
        engine.never_wait_for_others()?;
        Ok(engine)
    }

    /// Opens a profile that is already ours, creating it if there is none.
    pub fn open_profile(
        profile: &Profile,
        passphrase: Option<&str>,
        marks: Marks,
    ) -> Result<Self, Error> {
        let (db, held) = profile.open(passphrase)?;
        let me = match meta(&db, "identity")? {
            Some(bytes) => Identity::from_secret_bytes(&bytes)?,
            None => {
                let me = Identity::generate()?;
                set_meta(&db, "identity", &me.to_secret_bytes())?;
                me
            }
        };
        let check = Verifier::new()?;
        let mark = marks.claim(&mark_name(&me))?;
        let (marked, old_copy) = check_mark(&db, &mark)?;
        let old_copy = moving::begin(&db, marked, old_copy)?;
        let wrong_keys = meta(&db, WRONG_KEYS)?.is_some();

        let log = load_log(&db, &check)?;
        let mut engine = Self {
            db,
            me,
            check,
            log,
            group: None,
            position: None,
            address: None,
            broken: BTreeSet::new(),
            rejoins: BTreeMap::new(),
            asking: ASKING,
            looking_far: LOOKING_FAR,
            found_far: BTreeSet::new(),
            adding_back: BTreeMap::new(),
            refused: BTreeSet::new(),
            last_answered: MemberId([0; 32]),
            answering: false,
            compare_again: false,
            outbox: Vec::new(),
            events: Vec::new(),
            mark,
            marked: Cell::new(marked),
            timings: Timings::default(),
            announced: None,
            address_checked: None,
            renewed: 0,
            go_back_at: None,
            moves: BTreeMap::new(),
            renames: BTreeMap::new(),
            new_pictures: BTreeMap::new(),
            left_out_until: None,
            corrected: (0, 0),
            old_copy,
            clock_offset: 0,
            listening: false,
            reused_keys: BTreeSet::new(),
            said_cannot_send: false,
            cannot_keep: false,
            wrong_members: false,
            wrong_keys,
            repairing: REPAIRING,
            out_of_step: false,
            newer_unread: true,
            newer_group: false,
            asked_to_join: None,
            had: 0,
            visible: RefCell::default(),
            leaving: Leaving::default(),
            channels_noted: None,
            channels_sorted: None,
            missed: RefCell::default(),
            quiet: Vec::new(),
            waiting_from: 0,
            undo_fails: false,
            copy: moving::Copy::default(),
            said_stopped: false,
            _held: held,
        };
        engine.reload()?;
        engine.had = engine.last_number()?;
        // Finishes anything left over, such as a step whose keys turned out to be missing.
        let start = |engine: &mut Self| {
            engine.ask_for_right_keys()?;
            engine.start_counting_new()?;
            engine.note_given_up()?;
            engine.sort_out_old_posts()?;
            engine.sort_by_channel()?;
            engine.read_later()?;
            engine.read_newer()?;
            engine.settle()
        };
        match engine.together(start) {
            Ok(()) => engine.newer_unread = false,
            // Old messages can still be read. It tries again when the next item arrives, or soon.
            Err(e) if e.is_storage() => {}
            Err(e) => return Err(e),
        }
        Ok(engine)
    }

    /// Whether we could ever read what was sent at a step, as far as we know. Not if we deleted what
    /// we had from when we were a member then, or the others would send it all again.
    fn is_for_us(&self, step: HeaderId) -> Result<Option<bool>, Error> {
        let Some(log) = &self.log else {
            return Ok(None);
        };
        let Some(roster) = log.roster_at(step) else {
            return Ok(None);
        };
        if !roster.members().contains(&self.me()) {
            return Ok(Some(false));
        }
        let Some(start) = meta(&self.db, STARTED_AT)? else {
            return Ok(Some(true));
        };
        let start = HeaderId(start.try_into().map_err(|_| Error::Damaged)?);
        let let_in = log.ancestors(step).find(|id| log.adds(*id, self.me()));
        let before = |id: HeaderId| id != start && log.ancestors(start).any(|at| at == id);
        Ok(Some(let_in.is_some_and(|id| !before(id))))
    }

    /// Older versions did not mark posts that were never meant for us, and would ask for them.
    fn sort_out_old_posts(&mut self) -> Result<(), Error> {
        for state in [PENDING, UNREADABLE, REQUESTED, ASK_ONCE_MORE] {
            let steps: Vec<[u8; 32]> = self
                .db
                .prepare("SELECT DISTINCT step FROM posts WHERE state = ?1")?
                .query_map([state], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for step in steps {
                if self.is_for_us(HeaderId(step))? == Some(false) {
                    self.db.execute(
                        "UPDATE posts SET state = ?1 WHERE state = ?2 AND step = ?3",
                        params![NOT_OURS, state, step],
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Reads our MLS group back from storage, after starting or a cancelled transaction.
    fn reload(&mut self) -> Result<(), Error> {
        self.out_of_step = true;
        self.group = None;
        self.position = match meta(&self.db, "position")? {
            Some(p) => Some(HeaderId(p.try_into().map_err(|_| Error::Damaged)?)),
            None => None,
        };
        self.group = match meta(&self.db, "group")? {
            Some(id) => Group::load(&mls(&self.db)?, &id)?,
            None => None,
        };
        self.copy = moving::Copy::read(&self.db)?;
        self.leaving = Leaving::load(&self.db, std::mem::take(&mut self.leaving))?;
        self.out_of_step = false;
        Ok(())
    }

    /// Saves everything `work` does at once. Disks are slow, and one item can cause many changes.
    ///
    /// If anything cannot be saved, forgets it all, including what was about to be sent. Otherwise
    /// messages could go out that were encrypted with keys we would use again.
    pub(crate) fn together<T>(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.get_in_step()?;
        let (outbox, events) = (self.outbox.len(), self.events.len());
        let rejoin = self.rejoins.get(&self.me.id()).cloned();
        let waits = (self.asking, self.looking_far);
        let said_stopped = self.said_stopped;
        let wrong_members = self.wrong_members;
        let address = (self.address.clone(), self.announced);
        self.db.execute_batch("SAVEPOINT together")?;
        let result = work(self);
        // Changes made before any other error are kept. Each part undoes its own unfinished work.
        let failed = matches!(&result, Err(e) if e.is_storage());
        let saved = match failed {
            true => Ok(()),
            false => self.db.execute_batch("RELEASE together"),
        };
        if failed || saved.is_err() {
            self.outbox.truncate(outbox);
            self.events.truncate(events);
            (self.asking, self.looking_far) = waits;
            (self.address, self.announced) = address;
            self.said_stopped = said_stopped;
            self.wrong_members = wrong_members;
            self.undo()?;
            // Its keys were saved earlier, so it still works.
            self.rejoins.extend(rejoin.map(|r| (r.member(), r)));
        }
        saved?;
        result
    }

    /// Finishes undoing a change if that failed earlier. Call before changing anything.
    fn get_in_step(&mut self) -> Result<(), Error> {
        match self.out_of_step {
            true => self.undo(),
            false => Ok(()),
        }
    }

    /// Drops anything unsaved and reads our state back from storage.
    fn undo(&mut self) -> Result<(), Error> {
        // Nothing can be encrypted without the group, even if a line below fails.
        self.out_of_step = true;
        self.group = None;
        self.address_checked = None;
        (self.channels_noted, self.channels_sorted) = (None, None);
        *self.visible.borrow_mut() = Default::default();
        *self.missed.borrow_mut() = None;
        if self.undo_fails {
            return Err(rusqlite::Error::InvalidQuery.into());
        }
        if !self.db.is_autocommit() {
            self.db.execute_batch("ROLLBACK")?;
        }
        self.old_copy = meta_number(&self.db, OLD_COPY)?;
        self.wrong_keys = meta(&self.db, WRONG_KEYS)?.is_some();
        self.rejoins.remove(&self.me.id());
        self.log = load_log(&self.db, &self.check)?;
        self.reload()
    }

    /// Makes the engine safe to use after a panic. That can leave changes unsaved, and later ones
    /// would then look saved but be lost on exit, along with the record of which keys were used.
    pub fn recover(&mut self) -> Result<(), Error> {
        self.outbox.clear();
        self.events.clear();
        self.said_stopped = false;
        self.undo()?;
        // Asks again to be added back, if we need to be.
        self.together(Self::settle)
    }

    /// Tests use this to stop half-way through a change, as a panic would.
    #[doc(hidden)]
    pub fn panic_after(&mut self, work: impl FnOnce(&mut Self)) {
        let _ = self.together(|engine| -> Result<(), Error> {
            work(engine);
            std::panic::resume_unwind(Box::new("on purpose"))
        });
    }

    /// Tests use this to make writes fail part-way, after the profile grows by this much.
    #[doc(hidden)]
    pub fn limit_space(&self, pages: Option<u32>) -> Result<(), Error> {
        let used: u32 = self.db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
        let limit = pages.map_or(1_000_000, |more| used + more);
        let set = format!("PRAGMA max_page_count = {limit}");
        Ok(self.db.query_row(&set, [], |_| Ok(()))?)
    }

    /// Tests use this so a save that cannot happen fails at once.
    #[doc(hidden)]
    pub fn never_wait_for_others(&self) -> Result<(), Error> {
        Ok(self.db.busy_timeout(std::time::Duration::ZERO)?)
    }

    /// Whether every save is safely on the disk before we go on.
    #[doc(hidden)]
    pub fn waits_for_the_disk(&self) -> Result<bool, Error> {
        const FULL: i64 = 2;
        let level: i64 = self
            .db
            .pragma_query_value(None, "synchronous", |r| r.get(0))?;
        Ok(level >= FULL)
    }

    /// Whether our keys are for exactly the members in the log.
    #[doc(hidden)]
    pub fn keys_match_members(&self) -> Result<bool, Error> {
        let roster = self.position.and_then(|p| self.log.as_ref()?.roster_at(p));
        match (&self.group, roster) {
            // An error here means that someone's keys are not their own.
            (Some(group), Some(roster)) => {
                Ok(group.members().is_ok_and(|all| all == *roster.members()))
            }
            _ => Ok(true),
        }
    }

    /// True if our keys are for other people than the log lists. Only a fault in the app can cause
    /// that. Everyone checks each change, so the others have the right ones, and nobody can read what
    /// we send. So we only read until an admin's app adds us back with fresh keys, like an old copy.
    pub fn has_wrong_keys(&self) -> bool {
        self.is_old_copy() && self.wrong_keys && self.stopped().is_none()
    }

    /// Call before `settle`, which then asks for them. Returns whether it has just found that they are
    /// wrong.
    pub(crate) fn ask_for_right_keys(&mut self) -> Result<bool, Error> {
        if self.old_copy.is_some()
            || self.stopped().is_some()
            || self.has_left()
            || !self.is_in_group()
            || self.keys_match_members()?
        {
            return Ok(false);
        }
        // What we encrypted so far counts, or this would look like an older copy once it is over.
        let count = meta_number(&self.db, ENCRYPTED)?.ok_or(Error::Damaged)?;
        let tx = Nested::begin(&self.db)?;
        forget_key_packages(&tx)?;
        set_meta(&tx, OLD_COPY, &count.to_le_bytes())?;
        set_meta(&tx, WRONG_KEYS, &[1])?;
        tx.commit()?;
        (self.old_copy, self.wrong_keys) = (Some(count), true);
        Ok(true)
    }

    /// How often we encrypted this text for a group that had this member.
    #[doc(hidden)]
    pub fn times_sent_to(&self, wanted: &str, member: MemberId) -> Result<usize, Error> {
        let rows: Vec<(Vec<u8>, [u8; 32])> = self
            .db
            .prepare("SELECT message, step FROM sent")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let for_them = rows.into_iter().filter(|(message, step)| {
            let content = unpack(message);
            let there = self.log.as_ref().and_then(|l| l.roster_at(HeaderId(*step)));
            content.is_ok_and(|c| c.text().is_some_and(|t| t.text == wanted))
                && there.is_some_and(|r| r.members().contains(&member))
        });
        Ok(for_them.count())
    }

    /// Texts we sent again to a group with someone new, though everyone they were for could read a
    /// copy that is still carried.
    #[doc(hidden)]
    pub fn sent_again_needlessly(&self) -> Result<Vec<String>, Error> {
        let Some(log) = &self.log else {
            return Ok(Vec::new());
        };
        let rows: Vec<(Vec<u8>, [u8; 32], bool)> = self
            .db
            .prepare(
                "SELECT message, sent.step, body IS NOT NULL FROM sent JOIN posts ON id = post
                 ORDER BY sent.rowid",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut copies: BTreeMap<Vec<u8>, Vec<(HeaderId, bool)>> = BTreeMap::new();
        for (message, step, carried) in rows {
            let of_this = copies.entry(message).or_default();
            of_this.push((HeaderId(step), carried));
        }
        let members = |step| {
            log.roster_at(step)
                .map(|r| r.members())
                .ok_or(Error::Damaged)
        };
        let mut found = Vec::new();
        for (message, copies) in copies {
            let content = unpack(&message);
            let Some(Text { text, .. }) = content.as_ref().ok().and_then(Content::text) else {
                continue;
            };
            // Everyone an earlier copy was for. They may have lost it since.
            let mut before = members(copies[0].0)?.clone();
            for (n, (step, _)) in copies.iter().enumerate().skip(1) {
                let now = members(*step)?;
                let could_read = |who: &&MemberId| {
                    let steps = readable_steps(log, *step, **who);
                    let mut earlier = copies[..n].iter();
                    earlier.any(|(at, carried)| *carried && steps.contains(at))
                };
                let me = self.me();
                let others = before.intersection(now).filter(|who| **who != me);
                let others: Vec<_> = others.collect();
                // With none of them left, it waits for whoever is there. See `send_waiting`.
                let needless = !others.is_empty() && others.iter().all(could_read);
                if !now.is_subset(&before) && needless {
                    found.push(text.clone());
                }
                before.extend(now);
            }
        }
        Ok(found)
    }

    /// Records outside the profile how far it has got. Must succeed before anything is sent, so
    /// an older copy of the profile can always be recognised.
    fn save_mark(&self) -> Result<(), Error> {
        if !self.db.is_autocommit() {
            return Err(Error::Damaged);
        }
        let count = meta_number(&self.db, ENCRYPTED)?;
        // It encrypts nothing any more, but may have done so just before it became one. A restored backup
        // has no count until it is let in.
        if self.old_copy.is_some() && count.is_none_or(|c| c <= self.marked.get()) {
            return Ok(());
        }
        let count = count.ok_or(Error::Damaged)?;
        if count < self.marked.get() {
            return Err(Error::OldCopy);
        }
        if count != self.marked.get() {
            self.mark.write(count)?;
            self.marked.set(count);
        }
        Ok(())
    }

    /// True if the profile was replaced with an older copy. It can read but not send until an
    /// admin adds it back, since it would use the same keys twice.
    pub fn is_old_copy(&self) -> bool {
        self.old_copy.is_some()
    }

    fn check_may_encrypt(&self) -> Result<(), Error> {
        match self.old_copy {
            _ if self.stopped().is_some() => Err(Error::Stopped),
            Some(_) if self.wrong_keys => Err(Error::WrongKeys),
            Some(_) => Err(Error::OldCopy),
            None => Ok(()),
        }
    }

    /// The key for our relay-only endpoint. Kept, so invites still work after a restart.
    pub fn endpoint_secret(&self) -> Result<[u8; 32], Error> {
        if let Some(saved) = meta(&self.db, ENDPOINT)? {
            return saved.try_into().map_err(|_| Error::Damaged);
        }
        let secret = random_secret()?;
        let tx = Nested::begin(&self.db)?;
        set_meta(&tx, ENDPOINT, &secret)?;
        // Nobody can know it yet.
        set_meta(&tx, TOLD_AT, &encode_steps(&[]))?;
        tx.commit()?;
        Ok(secret)
    }

    /// The key for the endpoint we had before someone was removed, while no other member is known to
    /// have the new address.
    pub fn old_endpoint_secret(&self) -> Result<Option<[u8; 32]>, Error> {
        if self.stopped().is_some() {
            return Ok(None);
        }
        let old = meta(&self.db, OLD_ENDPOINT)?;
        old.map(|b| b.try_into().map_err(|_| Error::Damaged))
            .transpose()
    }

    /// How often we moved to a new address since starting, which is each time that someone was removed
    /// and the group moved to new keys.
    pub fn renewed(&self) -> u64 {
        self.renewed
    }

    /// Where we say that we can be reached.
    pub fn address(&self) -> Option<&([u8; 32], String)> {
        self.address.as_ref()
    }

    /// Whether someone who may know our address should not. `welcome` is who may.
    fn is_known_to_others(
        &self,
        log: &Log,
        told: Option<&[HeaderId]>,
        welcome: &BTreeSet<MemberId>,
    ) -> Result<bool, Error> {
        let others: Vec<[u8; 32]> = self
            .db
            .prepare_cached("SELECT member FROM knows_address")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        if others.iter().any(|m| !welcome.contains(&MemberId(*m))) {
            return Ok(true);
        }
        let now = log.roster();
        // Whoever is no admin any more may have let people in that we never hear of.
        let has_changed = |then: &Roster| {
            let is_out = |m: &MemberId| !welcome.contains(m);
            let demoted = |m: &MemberId| then.rank(*m) != Rank::NONE && now.rank(*m) == Rank::NONE;
            then.members().iter().any(|m| is_out(m) || demoted(m))
        };
        let since = told.map(|told| log.since(told));
        Ok(log.iter().any(|(id, _, then)| {
            since.as_ref().is_none_or(|since| since.contains(&id)) && has_changed(then)
        }))
    }

    /// Whom we let in on a version that lost, if they are not coming back. Nobody removed them, and the
    /// others may never have heard of them.
    fn left_out(&self, log: &Log, welcome: &BTreeSet<MemberId>) -> BTreeSet<MemberId> {
        let path: BTreeSet<_> = log.winning_path().iter().collect();
        let ours = log
            .iter()
            .filter(|(id, signed, _)| signed.header.author == self.me.id() && !path.contains(id));
        let added = ours.flat_map(|(_, signed, _)| &signed.header.changes);
        let added = added.filter_map(|c| match c {
            Change::Add(id) => Some(*id),
            _ => None,
        });
        added.filter(|id| !welcome.contains(id)).collect()
    }

    /// Takes a new address once someone who may know ours is not a member any more. They could go on
    /// seeing when we are online. Only those who are still in the group hear of the new one.
    fn renew_address(&mut self) -> Result<(), Error> {
        let Some(log) = &self.log else { return Ok(()) };
        if self.stopped().is_some() {
            return Ok(());
        }
        let version = (log.size(), log.tip(), self.is_current());
        if self.address_checked == Some(version) {
            return Ok(());
        }
        let members = log.roster().members().clone();
        // We also connect to those who are only out because of a split, and will be back.
        let back = self.will_be_back();
        let mut welcome = members.clone();
        welcome.extend(&back);
        let secret = self.endpoint_secret()?;
        let told = meta(&self.db, TOLD_AT)?.map(|t| decode_steps(&t));
        let told = told.transpose()?;
        if !self.is_current() {
            // We connect to everyone in this version already, and it may still lose.
            if let Some(mut told) = told {
                tell_at(log, &mut told);
                let tx = Nested::begin(&self.db)?;
                set_meta(&tx, TOLD_AT, &encode_steps(&told))?;
                add_to_known(&tx, &back)?;
                tx.commit()?;
            }
            self.address_checked = Some(version);
            return Ok(());
        }
        let renew = self.is_known_to_others(log, told.as_deref(), &welcome)?;
        let mut told = told.filter(|_| !renew).unwrap_or_default();
        tell_at(log, &mut told);
        let tx = Nested::begin(&self.db)?;
        set_meta(&tx, TOLD_AT, &encode_steps(&told))?;
        let mut new = None;
        if renew {
            let next = random_secret()?;
            if meta(&tx, OLD_ENDPOINT)?.is_none() {
                set_meta(&tx, OLD_ENDPOINT, &secret)?;
            }
            set_meta(&tx, ENDPOINT, &next)?;
            // Whoever missed an earlier change as well knows the one from before that.
            for member in members.iter().filter(|m| **m != self.me.id()) {
                tx.execute(
                    "INSERT OR IGNORE INTO not_heard VALUES (?1, ?2, ?3)",
                    params![member.0, secret, self.date()? as i64],
                )?;
            }
            let (now, date) = (self.now(), self.date()?);
            for member in self.left_out(log, &welcome) {
                tx.execute(
                    "INSERT OR IGNORE INTO to_tell (member, since, next) VALUES (?1, ?2, ?3)",
                    params![member.0, date as i64, (now + FIRST_KNOCK) as i64],
                )?;
            }
            tx.execute("DELETE FROM knows_address", [])?;
            // They lead to the old one.
            cancel_invites(&tx, self.now())?;
            new = Some(tetherless_net::endpoint_id(&next));
        }
        add_to_known(&tx, &back)?;
        // There is nobody to lose touch with.
        if members.len() == 1 {
            tx.execute("DELETE FROM meta WHERE name = ?1", [OLD_ENDPOINT])?;
        }
        for member in &members {
            tx.execute("DELETE FROM to_tell WHERE member = ?1", [member.0])?;
        }
        tx.commit()?;
        if let Some(new) = new {
            self.renewed += 1;
            self.announced = None;
            // It most likely gets the same relay. If not, `set_address` follows.
            if let Some((endpoint, _)) = &mut self.address {
                *endpoint = new;
            }
        }
        // If the group changed so that nobody can use the one we signed.
        self.tell_name()?;
        self.tell_picture()?;
        if self.address.is_some() && (renew || self.signed_address()?.is_none()) {
            self.announce()?;
        }
        self.address_checked = Some(version);
        Ok(())
    }

    /// A member has our latest address, and passes it on. So the old one has had its use, except for
    /// members we have not heard from.
    pub fn knows_our_address(&mut self, member: MemberId) -> Result<(), Error> {
        let tx = Nested::begin(&self.db)?;
        tx.execute("DELETE FROM meta WHERE name = ?1", [OLD_ENDPOINT])?;
        tx.execute("DELETE FROM not_heard WHERE member = ?1", [member.0])?;
        Ok(tx.commit()?)
    }

    /// How new the address is that we last signed.
    pub fn address_date(&self) -> Result<Option<u64>, Error> {
        Ok(self.signed_address()?.map(|s| s.address.since))
    }

    /// Whether something new has not been passed on yet.
    pub fn has_outbox(&self) -> bool {
        !self.outbox.is_empty()
    }

    /// Whether this is the post in which we last told everyone our address.
    pub fn is_our_address(&self, post: PostId) -> bool {
        self.announced == Some(post)
    }

    /// The secret of an old address to go back to for a moment, if it is time. A member whose address
    /// changed while they and we were apart may know only that one. It is not kept open, since those
    /// who were removed know it too.
    pub fn time_to_go_back(&mut self) -> Result<Option<[u8; 32]>, Error> {
        if !self.is_current() {
            return Ok(None);
        }
        let now = self.now();
        let Some(at) = self.go_back_at else {
            self.go_back_at = Some(now + random_in(GO_BACK_FIRST)?);
            return Ok(None);
        };
        // The clock may have been put back since.
        if now < at && at - now <= GO_BACK_AGAIN.end {
            return Ok(None);
        }
        self.go_back_at = Some(now + random_in(GO_BACK_AGAIN)?);
        let oldest = self.trusted()?.saturating_sub(GO_BACK_FOR) as i64;
        self.db
            .execute("DELETE FROM not_heard WHERE since < ?1", [oldest])?;
        let members: Vec<([u8; 32], [u8; 32])> = self
            .db
            .prepare_cached("SELECT member, secret FROM not_heard ORDER BY random()")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut members = members.into_iter();
        let found = members.find(|(m, _)| self.is_member(MemberId(*m)));
        Ok(found.map(|(_, secret)| secret))
    }

    /// What we last signed about our address, if those who are up to date can use it.
    fn signed_address(&self) -> Result<Option<SignedAddress>, Error> {
        let find = "SELECT record FROM signed_addresses WHERE member = ?1";
        let saved: Option<Vec<u8>> = self
            .db
            .query_row(find, [self.me().0], |r| r.get(0))
            .optional()?;
        let Some(saved) = saved else { return Ok(None) };
        let saved: SignedAddress = postcard::from_bytes(&saved).map_err(|_| Error::Damaged)?;
        let applies = self.reach().contains(&saved.address.step);
        let same = self.address.as_ref().is_some_and(|(endpoint, relay)| {
            saved.address.endpoint == *endpoint && saved.address.relay == *relay
        });
        Ok((applies && same).then_some(saved))
    }

    /// Someone's address from another member. We only use it if we know who had been removed when they
    /// said so, or we could pass it on to those people.
    fn receive_address(&mut self, signed: SignedAddress) -> Result<(), Error> {
        let (member, address) = (signed.member(), &signed.address);
        if member == self.me() {
            return self.receive_our_address(signed);
        }
        if !self.is_member(member)
            || !is_relay(&address.relay)
            || i64::try_from(address.since).is_err()
            || !self.reach().contains(&address.step)
        {
            return Ok(());
        }
        let known = self.address_dates()?.get(&member).copied();
        if known.is_some_and(|since| since >= address.since) || !self.check.check_address(&signed) {
            return Ok(());
        }
        // Whatever we leave out now is offered again when we next connect.
        let now = self.now();
        if !is_within(&mut self.moves, member, now, MAX_MOVES) {
            return Ok(());
        }
        let tx = Nested::begin(&self.db)?;
        save_signed_address(&tx, member, &signed)?;
        let (endpoint, relay) = (&address.endpoint, &address.relay);
        save_address(&tx, member, endpoint, relay, address.since)?;
        tx.commit()?;
        self.outbox.push(Item::Address(signed));
        Ok(())
    }

    /// Something we said that is newer than what we know of. We went back to an old copy of the profile
    /// since, so others would take what we say now for something old.
    fn receive_our_address(&mut self, signed: SignedAddress) -> Result<(), Error> {
        // It is where the copy is that counts.
        if self.stopped().is_some() {
            return Ok(());
        }
        let Address {
            endpoint,
            relay,
            since,
            ..
        } = signed.address.clone();
        let find = "SELECT since FROM signed_addresses WHERE member = ?1";
        let ours: Option<i64> = self
            .db
            .query_row(find, [self.me().0], |r| r.get(0))
            .optional()?;
        let is_newer = ours.is_none_or(|ours| (ours as u64) < since);
        if !is_newer || i64::try_from(since).is_err() || !self.check.check_address(&signed) {
            return Ok(());
        }
        // The other may be a second PC with a copy of this profile, which does the same as we do.
        let (count, last) = self.corrected;
        let wait = match count.checked_sub(CORRECTIONS) {
            Some(more) => CORRECT_AGAIN << more.min(8),
            None => 0,
        };
        let now = self.now();
        if now.abs_diff(last) < wait {
            return Ok(());
        }
        self.corrected = (count.saturating_add(1), now);
        let tx = Nested::begin(&self.db)?;
        let said = pack(&Content::Presence {
            endpoint,
            relay,
            since,
        });
        set_meta(&tx, ANNOUNCED, &said)?;
        tx.execute(
            "DELETE FROM signed_addresses WHERE member = ?1",
            [self.me.id().0],
        )?;
        tx.commit()?;
        // Until then, `renew_address` does this once we are.
        match self.is_current() {
            true => self.announce(),
            false => Ok(()),
        }
    }

    /// How new the signed address is that we have of each member.
    pub fn address_dates(&self) -> Result<BTreeMap<MemberId, u64>, Error> {
        let all: Vec<([u8; 32], i64)> = self
            .db
            .prepare_cached("SELECT member, since FROM signed_addresses")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let all = all
            .into_iter()
            .map(|(m, since)| (MemberId(m), since as u64));
        Ok(all.filter(|(m, _)| self.is_member(*m)).collect())
    }

    /// The addresses of members that a peer lacks, or has older ones of.
    pub fn addresses_missing_from(
        &self,
        have: &BTreeMap<MemberId, u64>,
    ) -> Result<Vec<Item>, Error> {
        self.save_mark()?;
        let mut items = Vec::new();
        for (member, since) in self.address_dates()? {
            if have.get(&member).is_some_and(|theirs| *theirs >= since) {
                continue;
            }
            let find = "SELECT record FROM signed_addresses WHERE member = ?1";
            let record: Vec<u8> = self.db.query_row(find, [member.0], |r| r.get(0))?;
            let record = postcard::from_bytes(&record).map_err(|_| Error::Damaged)?;
            items.push(Item::Address(record));
        }
        Ok(items)
    }

    /// Whom to connect to, each with all their addresses, latest first. Never someone who is out of
    /// the group: whoever connects shows their own address.
    pub fn to_dial(&self) -> Result<Vec<Vec<Contact>>, Error> {
        let Some(log) = self.log.as_ref().filter(|_| self.stopped().is_none()) else {
            return Ok(Vec::new());
        };
        // They know, so there is nothing more to say.
        if self.is_out()? {
            return Ok(Vec::new());
        }
        let mut members = log.roster().members().clone();
        members.extend(self.will_be_back());
        members.remove(&self.me());
        let all = members.into_iter().map(|member| self.addresses_of(member));
        let mut all = all.collect::<Result<Vec<_>, _>>()?;
        all.retain(|addresses| !addresses.is_empty());
        Ok(all)
    }

    /// Only that person can answer at any of these, so the old ones are safe to try.
    fn addresses_of(&self, member: MemberId) -> Result<Vec<Contact>, Error> {
        let contact = |r: &rusqlite::Row<'_>| {
            Ok(Contact {
                member,
                endpoint: r.get(0)?,
                relay: r.get(1)?,
            })
        };
        let latest = "SELECT endpoint, relay FROM contacts
                      WHERE member = ?1 AND endpoint IS NOT NULL";
        let latest = self.db.query_row(latest, [member.0], contact).optional()?;
        let Some(latest) = latest else {
            return Ok(Vec::new());
        };
        let earlier: Vec<Contact> = self
            .db
            .prepare_cached(
                "SELECT endpoint, relay FROM addresses WHERE member = ?1 AND endpoint != ?2
                 ORDER BY since DESC",
            )?
            .query_map(params![member.0, latest.endpoint], contact)?
            .collect::<Result<_, _>>()?;
        Ok([vec![latest], earlier].concat())
    }

    /// Whether this person is out because of us, and may not know it yet.
    pub fn is_to_be_told(&self, member: MemberId) -> Result<bool, Error> {
        let find = "SELECT EXISTS (SELECT 1 FROM to_tell WHERE member = ?1)";
        Ok(self.db.query_row(find, [member.0], |r| r.get(0))?)
    }

    /// They know now, or could.
    pub fn was_told(&mut self, member: MemberId) -> Result<(), Error> {
        self.db
            .execute("DELETE FROM to_tell WHERE member = ?1", [member.0])?;
        Ok(())
    }

    /// They answered a call, so they know that we are online.
    pub fn reached(&mut self, member: MemberId) -> Result<(), Error> {
        let next = self.now() + random_in(KNOCK_AGAIN)?;
        self.db.execute(
            "UPDATE to_tell SET knocks = knocks + 1, next = ?2 WHERE member = ?1",
            params![member.0, next as i64],
        )?;
        Ok(())
    }

    /// Someone to tell now that they are out, with the addresses to try at once: their latest, and one
    /// from before it in case they went back to an old copy of their profile.
    pub fn next_to_tell(&mut self) -> Result<Option<Vec<Contact>>, Error> {
        if !self.is_current() {
            return Ok(None);
        }
        let now = self.now();
        self.db.execute(
            "DELETE FROM to_tell WHERE since < ?1 OR knocks >= ?2",
            params![self.trusted()?.saturating_sub(TELL_FOR) as i64, MAX_KNOCKS],
        )?;
        // A clock that was ahead would otherwise put it off for years.
        self.db.execute(
            "UPDATE to_tell SET next = ?1 WHERE next > ?2",
            [now as i64, (now + KNOCK_AGAIN.end) as i64],
        )?;
        let find = "SELECT member, tries FROM to_tell WHERE next <= ?1 ORDER BY next LIMIT 1";
        let due: Option<([u8; 32], i64)> = self
            .db
            .query_row(find, [now as i64], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((member, tries)) = due else {
            return Ok(None);
        };
        let next = now + random_in(TRY_AGAIN)?;
        self.db.execute(
            "UPDATE to_tell SET tries = tries + 1, next = ?2 WHERE member = ?1",
            params![member, next as i64],
        )?;
        let mut addresses = self.addresses_of(MemberId(member))?;
        if addresses.is_empty() {
            return Ok(None);
        }
        if addresses.len() > 2 {
            let earlier = addresses.len() - 1;
            addresses.swap(1, 1 + tries as usize % earlier);
            addresses.truncate(2);
        }
        Ok(Some(addresses))
    }

    pub fn now(&self) -> u64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        now + self.clock_offset
    }

    /// The date to store things under. If the clock went back, it is probably wrong now, and
    /// anything dated by it would be deleted as soon as it is put right.
    fn date(&self) -> Result<u64, Error> {
        Ok(self.now().max(meta_number(&self.db, LATEST)?.unwrap_or(0)))
    }

    /// The time to delete things by. If the clock is far past the latest time we trust, this is that
    /// time. Either the app was closed for long, or the clock is wrong, and then everything would be
    /// deleted weeks too early. See `expire` and `compare_clocks` for when the clock is believed.
    fn trusted(&self) -> Result<u64, Error> {
        let now = self.now();
        let latest = meta_number(&self.db, LATEST)?.unwrap_or(now);
        Ok(match now > latest.saturating_add(CLOCK_SETTLES) {
            true => latest,
            false => now,
        })
    }

    /// The date to work out by what still matters. Like `date`, unless that may be far too late.
    fn trusted_date(&self) -> Result<u64, Error> {
        Ok(self
            .trusted()?
            .max(meta_number(&self.db, LATEST)?.unwrap_or(0)))
    }

    /// Whether the clock has been far from the times we know for long enough to believe it. Only days on
    /// which someone could have said that it is wrong count. `days` is how many, if nobody did.
    fn has_settled(&self, days: u64) -> Result<bool, Error> {
        let days = match meta(&self.db, CLOCK_DENIED)? {
            Some(_) => CLOCK_DISPUTED,
            None => days,
        };
        if self.listening {
            self.count_day(CLOCK_WAIT, CLOCK_DISPUTED)?;
        }
        Ok(self.days(CLOCK_WAIT)?.1 >= days)
    }

    /// Counts today under this name, unless it was already or there are enough.
    fn count_day(&self, name: &str, enough: u64) -> Result<(), Error> {
        let now = self.now();
        let (last, days) = self.days(name)?;
        if days < enough && (days == 0 || now.abs_diff(last) >= ANOTHER_DAY) {
            let days = [now.to_le_bytes(), (days + 1).to_le_bytes()];
            set_meta(&self.db, name, &days.concat())?;
        }
        Ok(())
    }

    /// When a day was last counted under this name, and how many there are.
    fn days(&self, name: &str) -> Result<(u64, u64), Error> {
        let saved = meta(&self.db, name)?.unwrap_or_default();
        let number = |at: usize| {
            let bytes = saved.get(at..at + 8).and_then(|b| b.try_into().ok());
            bytes.map_or(0, u64::from_le_bytes)
        };
        Ok((number(0), number(8)))
    }

    /// Believes the clock from now on.
    fn trust(&self, now: u64) -> Result<(), Error> {
        set_meta(&self.db, LATEST, &now.to_le_bytes())?;
        self.forget_meta(&[CLOCK_WAIT, CLOCK_DENIED])
    }

    fn forget_meta(&self, names: &[&str]) -> Result<(), Error> {
        for name in names {
            self.db
                .prepare_cached("DELETE FROM meta WHERE name = ?1")?
                .execute([name])?;
        }
        Ok(())
    }

    /// Compares our clock with what those of the members we are connected to say now, one for each. A
    /// few may be wrong or lie, so most of them have to agree. Call this every second or so, also if
    /// nobody is there. Returns whether we believe ours from now on, so `expire` has something to do.
    pub fn compare_clocks(&mut self, theirs: &[u64]) -> Result<bool, Error> {
        let now = self.now();
        let ahead = self.trusted()? < now;
        if !ahead && meta(&self.db, CLOCK_BACK)?.is_none() {
            return Ok(false);
        }
        if !theirs.is_empty() {
            let agree = theirs.iter().filter(|t| t.abs_diff(now) <= CLOCK_SETTLES);
            let agree = 2 * agree.count() > theirs.len();
            if agree && ahead {
                self.trust(now)?;
                return Ok(true);
            }
            let denied = meta(&self.db, CLOCK_DENIED)?.is_some();
            if agree && denied {
                self.forget_meta(&[CLOCK_DENIED])?;
            } else if !agree && !denied {
                set_meta(&self.db, CLOCK_DENIED, &[])?;
            }
        }
        self.has_settled(if ahead { CLOCK_DAYS } else { CLOCK_BACK_DAYS })
    }

    /// We are connected to another member.
    pub fn heard_someone(&mut self) -> Result<(), Error> {
        let now = self.trusted_date()?;
        let last = meta_number(&self.db, HEARD)?;
        self.forget_meta(&[QUIET])?;
        self.note_return(last, now)?;
        if last.is_none_or(|last| now.abs_diff(last) >= HEARD_AGAIN) {
            set_meta(&self.db, HEARD, &now.to_le_bytes())?;
            self.note_channels_then()?;
        }
        Ok(())
    }

    /// We have been on a relay for long enough to hear from someone, and did not. Days on which the app
    /// was closed say nothing.
    pub fn heard_nothing(&mut self) -> Result<(), Error> {
        self.count_day(QUIET, QUIET_DAYS)
    }

    /// Whether we have not been connected to anyone for so long that we may have been removed, and
    /// nobody could tell us.
    pub fn heard_nobody(&self) -> Result<bool, Error> {
        let others = self.roster().is_some_and(|r| r.members().len() > 1);
        let stopped = self.has_left() || self.stopped().is_some();
        if !others || stopped || self.is_removed() || !self.was_let_in() {
            return Ok(false);
        }
        let last = meta_number(&self.db, HEARD)?;
        let long = match last {
            Some(last) => self.trusted()? >= last.saturating_add(NOBODY_FOR),
            None => false,
        };
        Ok(long && self.days(QUIET)?.1 >= QUIET_DAYS)
    }

    pub fn identity(&self) -> &Identity {
        &self.me
    }

    pub fn verifier(&self) -> &Verifier {
        &self.check
    }

    pub fn me(&self) -> MemberId {
        self.me.id()
    }

    pub fn community(&self) -> Option<HeaderId> {
        match &self.log {
            Some(log) => Some(log.community()),
            None => meta(&self.db, "joining")
                .ok()??
                .try_into()
                .ok()
                .map(HeaderId),
        }
    }

    pub fn roster(&self) -> Option<&Roster> {
        self.log.as_ref().map(Log::roster)
    }

    pub fn log_tip(&self) -> Option<HeaderId> {
        self.log.as_ref().map(Log::tip)
    }

    pub fn is_member(&self, id: MemberId) -> bool {
        self.roster().is_some_and(|r| r.members().contains(&id))
    }

    /// True for current members and anyone who ever was one, on any version of the log.
    pub fn was_ever_member(&self, id: MemberId) -> bool {
        self.log
            .as_ref()
            .is_some_and(|l| l.iter().any(|(_, _, r)| r.members().contains(&id)))
    }

    /// True once we can read and send with the current members.
    pub fn is_current(&self) -> bool {
        let Some(log) = &self.log else { return false };
        self.group.is_some()
            && self.old_copy.is_none()
            && !self.has_left()
            && !self.leaving.coming_back
            && self.position == Some(log.tip())
            && self.is_member(self.me())
            && log.beyond_us().is_none()
            && self.is_right_copy()
    }

    /// Whether we have been let in. A newer app may have changed the group since.
    pub fn is_in(&self) -> bool {
        self.is_current()
            || self.cannot_follow().is_some() && self.is_in_group() && !self.has_left()
    }

    /// Who changed the group in a way that only a newer version of the app understands. We may not
    /// know who is in it now, so until we are updated, we only read.
    pub fn cannot_follow(&self) -> Option<MemberId> {
        self.log.as_ref().and_then(Log::beyond_us)
    }

    /// Whether an update is what it takes to join the group we were invited to.
    pub fn cannot_join_yet(&self) -> bool {
        self.newer_group || self.cannot_follow().is_some() && !self.is_in_group()
    }

    /// Whether removing or demoting that person would undo what they changed, and let us go on.
    pub fn may_undo_newer(&self) -> bool {
        let may = |l: &Log| {
            let rank = l.roster().rank(self.me());
            l.outranks_beyond(self.me())
                && l.beyond_us()
                    .is_some_and(|who| l.roster().may_remove(rank, who))
        };
        self.is_in() && self.check_may_encrypt().is_ok() && self.log.as_ref().is_some_and(may)
    }

    /// The admins who may have made what keeps us from going on, if removing or demoting one of them
    /// would undo it. Only for the owner. Two admins who changed something at once also get here, but
    /// that repairs itself, so this must never be done without asking.
    pub fn held_up_by(&self) -> BTreeSet<MemberId> {
        let none = BTreeSet::new();
        let (Some(log), Some(at)) = (&self.log, self.position) else {
            return none;
        };
        if self.is_current() || self.is_old_copy() || !self.is_in_group() {
            return none;
        }
        let Some(before) = log.roster_at(at) else {
            return none;
        };
        let is_owner = [log.roster(), before]
            .iter()
            .all(|r| r.rank(self.me()) == Rank::OWNER);
        if !is_owner || !log.outranks_beyond(self.me()) || !log.owner_would_win_from(at) {
            return none;
        }
        let may = |who: &MemberId| {
            [log.roster(), before]
                .iter()
                .all(|r| r.admins().contains(who) && r.may_remove(Rank::OWNER, *who))
        };
        let authors = log.authors_in_the_way(at).into_iter();
        authors.filter(may).collect()
    }

    /// Whether we were ever let in. While joining, we have some of the log before that.
    pub fn was_let_in(&self) -> bool {
        self.position.is_some()
    }

    /// Our rank in the current member list.
    pub fn my_rank(&self) -> Rank {
        self.roster().map_or(Rank::NONE, |r| r.rank(self.me()))
    }

    /// Returns what to send now. Holds everything back if the mark cannot be saved, and says so.
    pub fn take_outbox(&mut self) -> Vec<Item> {
        if self.get_in_step().is_err() || self.save_mark().is_err() {
            if !std::mem::replace(&mut self.said_cannot_send, true) {
                self.events.push(Event::CannotSend);
            }
            return Vec::new();
        }
        self.said_cannot_send = false;
        std::mem::take(&mut self.outbox)
    }

    /// Whether `Event::CannotSend` still holds.
    pub fn cannot_send(&self) -> bool {
        self.said_cannot_send
    }

    /// Whether what others send cannot be saved now. It is asked for again, so nothing is lost yet.
    pub fn cannot_keep(&self) -> bool {
        self.cannot_keep
    }

    /// Whether our last change to the group was stopped, because the encryption would not have had
    /// exactly the members in the log. Only a fault in the app can cause that.
    pub fn wrong_members(&self) -> bool {
        self.wrong_members
    }

    /// Call once for everything that was changed together, so one part that worked cannot hide that
    /// another did not.
    fn note_members(&mut self, result: &Result<(), Error>) {
        match result {
            Ok(()) => self.wrong_members = false,
            Err(e) if e.is_wrong_members() => {
                if !std::mem::replace(&mut self.wrong_members, true) {
                    self.events.push(Event::WrongMembers);
                }
                // If this fails, `catch_up` tries again.
                let _ = self.check_our_keys();
            }
            Err(_) => {}
        }
    }

    /// After a change was stopped, looks whether our keys were wrong before it.
    fn check_our_keys(&mut self) -> Result<(), Error> {
        self.together(|engine| match engine.ask_for_right_keys()? {
            true => {
                engine.events.push(Event::WrongKeys);
                engine.settle()
            }
            false => Ok(()),
        })
    }

    /// If something could not be saved, tries whether something can be now. Nobody may send anything for
    /// days, and the warning would stay all that time.
    pub fn try_to_keep(&mut self) -> Result<(), Error> {
        if self.cannot_keep {
            self.together(|e| set_meta(&e.db, ROOM, &[0; 64 * 1024]))?;
            self.together(|e| e.forget_meta(&[ROOM]))?;
            self.cannot_keep = false;
        }
        Ok(())
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        let mut events = std::mem::take(&mut self.events);
        // Nobody can see what someone wrote in a channel that was deleted.
        events.retain(|e| !matches!(e, Event::Message(m) if !self.has_channel(m.channel)));
        events
    }

    // Creating and joining

    pub fn create_community(&mut self) -> Result<HeaderId, Error> {
        if self.log.is_some() {
            return Err(Error::AlreadyInCommunity);
        }
        self.newer_group = false;
        let tx = Nested::begin(&self.db)?;
        // Nothing came of an invite we tried earlier.
        tx.execute("DELETE FROM meta WHERE name = 'joining'", [])?;
        let (group, hash) = Group::create(&mls(&tx)?, &self.me)?;
        let signed = self.me.sign_header(Header::first(self.me.id(), hash))?;
        let log = Log::new(signed.clone(), &self.check)?;
        let id = log.community();
        save_step(&tx, id, &signed.encode(), None)?;
        save_position(&tx, id, &group)?;
        save_fresh_keys(&tx, self.old_copy)?;
        tx.commit()?;
        (self.old_copy, self.wrong_keys) = (None, false);
        (self.log, self.group, self.position) = (Some(log), Some(group), Some(id));
        self.announce()?;
        Ok(id)
    }

    /// Makes an invite and remembers only its fingerprint.
    pub fn create_invite(&mut self) -> Result<Invite, Error> {
        let community = self.community().ok_or(Error::NotMember)?;
        self.check_may_encrypt()?;
        if !self.is_current() {
            return Err(self.why_not_current());
        }
        if self.my_rank() == Rank::NONE {
            return Err(Error::NotAdmin);
        }
        if self.shuts_out_newcomers() {
            return Err(Error::OldGroup);
        }
        let (endpoint, relay) = self.address.clone().ok_or(Error::Offline)?;
        let secret = InviteSecret::generate()?;
        let expires = self.now() + INVITE_SECONDS;
        self.db.execute(
            "INSERT INTO invites VALUES (?1, ?2)",
            params![secret.fingerprint(), expires as i64],
        )?;
        Ok(Invite {
            community,
            inviter: self.me(),
            relay_only_endpoint: endpoint,
            relay_url: relay,
            expires,
            secret,
        })
    }

    fn shuts_out_newcomers(&self) -> bool {
        self.log.as_ref().is_some_and(Log::shuts_out_newcomers)
    }

    pub fn invite_is_valid(&self, fingerprint: &[u8; 32]) -> Result<bool, Error> {
        let expires: Option<i64> = self
            .db
            .query_row(
                "SELECT expires FROM invites WHERE fingerprint = ?1",
                [fingerprint],
                |r| r.get(0),
            )
            .optional()?;
        Ok(expires.is_some_and(|e| self.now() < e as u64))
    }

    /// Our invites that still work, oldest first.
    pub fn unused_invites(&self) -> Result<Vec<Unused>, Error> {
        let find =
            "SELECT fingerprint, rowid, expires FROM invites WHERE expires > ?1 ORDER BY rowid";
        let mut find = self.db.prepare_cached(find)?;
        let found = find.query_map([self.now() as i64], |r| {
            Ok(Unused {
                fingerprint: r.get(0)?,
                number: r.get(1)?,
                expires: r.get::<_, i64>(2)? as u64,
            })
        })?;
        Ok(found.collect::<Result<_, _>>()?)
    }

    /// The invite no longer works, even if someone is using it at this moment and is not in yet.
    pub fn cancel_invite(&mut self, fingerprint: &[u8; 32]) -> Result<(), Error> {
        self.get_in_step()?;
        self.db
            .execute("DELETE FROM invites WHERE fingerprint = ?1", [fingerprint])?;
        Ok(())
    }

    /// How many unused invites were cancelled because the group changed, since `saw_cancelled`.
    pub fn cancelled_invites(&self) -> Result<u64, Error> {
        Ok(meta_number(&self.db, CANCELLED)?.unwrap_or(0))
    }

    /// The person knows about these.
    pub fn saw_cancelled(&mut self) -> Result<(), Error> {
        self.get_in_step()?;
        self.db
            .execute("DELETE FROM meta WHERE name = ?1", [CANCELLED])?;
        Ok(())
    }

    /// Who added each member. Leaves out anyone added on two versions of the group, since whoever
    /// repaired that did not invite them.
    pub fn inviters(&self) -> BTreeMap<MemberId, MemberId> {
        let Some(log) = &self.log else {
            return BTreeMap::new();
        };
        let path: BTreeSet<_> = log.winning_path().iter().copied().collect();
        let added = |header: &Header| -> Vec<MemberId> {
            let added = header.changes.iter().filter_map(|c| match c {
                Change::Add(id) => Some(*id),
                _ => None,
            });
            added.collect()
        };
        // One whose other half we did not keep came after its author lost their authority. They may have
        // made it up since then.
        let late = self.steps_without_half().unwrap_or_default();
        let lost = log
            .iter()
            .filter(|(id, ..)| !path.contains(id) && !late.contains(id));
        let lost: BTreeSet<_> = lost.flat_map(|(_, s, _)| added(&s.header)).collect();
        // The latest counts, since they may have been removed and invited back.
        let steps = log.winning_path().iter().filter_map(|id| log.get(*id));
        let who = steps.flat_map(|s| added(&s.header).into_iter().map(|id| (id, s.header.author)));
        let mut who: BTreeMap<_, _> = who.collect();
        who.retain(|id, _| self.is_member(*id) && !lost.contains(id));
        who
    }

    /// Whom each person may have let in, where `inviters` cannot tell. These were added on two versions of
    /// the group, which an admin can also do on purpose, to hide that they let someone in.
    pub fn maybe_invited(&self) -> BTreeMap<MemberId, BTreeSet<MemberId>> {
        let known = self.inviters();
        let mut maybe: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for (_, step, _) in self.log.iter().flat_map(|log| log.iter()) {
            for change in &step.header.changes {
                if let Change::Add(id) = change
                    && self.is_member(*id)
                    && !known.contains_key(id)
                {
                    maybe.entry(step.header.author).or_default().insert(*id);
                }
            }
        }
        maybe
    }

    /// Prepares to join. Returns the key package to give the inviter.
    ///
    /// Someone who was removed keeps their profile, and can be invited back to the same community. They
    /// may not know that they were, if everyone moved while they were away.
    pub fn start_join(&mut self, invite: &Invite) -> Result<Vec<u8>, Error> {
        if let Some(log) = &self.log
            && (log.community() != invite.community || self.will_be_added_back())
        {
            return Err(Error::AlreadyInCommunity);
        }
        if invite.is_expired(self.now()) {
            return Err(Error::Expired);
        }
        self.newer_group = false;
        let tx = Nested::begin(&self.db)?;
        set_meta(&tx, "joining", &invite.community.0)?;
        let invited = invite.expires.saturating_sub(INVITE_SECONDS);
        set_meta(&tx, INVITED, &invited.to_le_bytes())?;
        if self.has_left() {
            set_meta(&tx, leaving::CHOSE, &self.now().to_le_bytes())?;
        }
        let package = key_package(&mls(&tx)?, &self.me)?;
        tx.commit()?;
        self.asked_to_join = Some(Instant::now());
        Ok(package)
    }

    /// Checks someone's request to join. `peer` is who the connection proved they are.
    pub fn check_join(
        &self,
        peer: MemberId,
        secret: &InviteSecret,
        package: &[u8],
    ) -> Result<([u8; 32], Newcomer), Error> {
        let fingerprint = secret.fingerprint();
        let newcomer = Newcomer::parse(&mls(&self.db)?, package)?;
        if !self.invite_is_valid(&fingerprint)? || newcomer.id != peer || self.is_member(peer) {
            return Err(Error::BadInvite);
        }
        // An invite from before the update. They would be listed, but never get in.
        if self.shuts_out_newcomers() {
            return Err(Error::BadInvite);
        }
        Ok((fingerprint, newcomer))
    }

    /// Adds everyone waiting in one step. Each invite is used up in the same transaction.
    pub fn admit(&mut self, waiting: Vec<([u8; 32], Newcomer)>) -> Result<(), Error> {
        // Only a person may decide to override that, not the app.
        if self.cannot_follow().is_some() {
            return Err(Error::NeedsUpdate);
        }
        let (mut used, mut added) = (BTreeSet::new(), BTreeSet::new());
        let (mut newcomers, mut changes) = (Vec::new(), Vec::new());
        for (fingerprint, newcomer) in waiting {
            let id = newcomer.id;
            let fresh = !self.is_member(id) && !added.contains(&id);
            if fresh && self.invite_is_valid(&fingerprint)? && used.insert(fingerprint) {
                // On another PC than before, they need new keys once more, and are waiting for that.
                self.adding_back.remove(&id);
                added.insert(id);
                changes.push((Change::Add(id), Some(fingerprint)));
                newcomers.push(newcomer);
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        let result = self.commit_what_works(&changes, &newcomers);
        self.note_members(&result);
        result
    }

    /// Makes changes in one step, each with the invite it uses up. If they do not work together,
    /// makes each that works by itself. One person's keys may be made to clash with another's, and
    /// that must not hold up everyone else.
    fn commit_what_works(
        &mut self,
        changes: &[(Change, Option<[u8; 32]>)],
        newcomers: &[Newcomer],
    ) -> Result<(), Error> {
        if changes.is_empty() {
            return Ok(());
        }
        let mut commit = |part: &[(Change, Option<[u8; 32]>)]| {
            let changes = part.iter().map(|(change, _)| change.clone()).collect();
            let invites = part.iter().filter_map(|(_, invite)| *invite).collect();
            self.commit_part(changes, newcomers, &invites)
        };
        let mut result = commit(changes);
        if changes.len() > 1 && matches!(&result, Err(e) if !e.is_storage()) {
            result = Ok(());
            for one in changes.chunks(1) {
                match commit(one) {
                    Err(e) if e.is_storage() => return Err(e),
                    one => result = both(result, one),
                }
            }
        }
        result
    }

    // Changing membership

    pub fn remove(&mut self, id: MemberId) -> Result<(), Error> {
        self.commit(vec![Change::Remove(id)], &[], &BTreeSet::new())
    }

    pub fn set_admins(&mut self, admins: Vec<MemberId>) -> Result<(), Error> {
        self.commit(vec![Change::SetAdmins(admins)], &[], &BTreeSet::new())
    }

    // Channels

    /// The channels there are now. The first one is always there.
    pub fn channels(&self) -> &[Channel] {
        self.roster().map_or(&[], Roster::channels)
    }

    fn has_channel(&self, id: ChannelId) -> bool {
        self.roster().is_some_and(|r| r.channel(id).is_some())
    }

    /// Deleted channels whose messages we still have, the latest first.
    pub fn deleted_channels(&self) -> Result<Vec<Deleted>, Error> {
        let mut deleted: Vec<Deleted> = self
            .db
            .prepare_cached(
                "SELECT id, name, deleted FROM channels WHERE deleted IS NOT NULL
                 ORDER BY deleted DESC, name",
            )?
            .query_map([], |r| {
                Ok(Deleted {
                    id: ChannelId(r.get(0)?),
                    name: r.get(1)?,
                    until: (r.get::<_, i64>(2)? as u64).saturating_add(KEEP_DELETED),
                })
            })?
            .collect::<Result<_, _>>()?;
        // It may have been deleted on a version that lost, which we never followed.
        for channel in deleted.iter_mut().filter(|c| c.name.is_empty()) {
            let log = self.log.as_ref();
            let log = log.filter(|log| log.real_channels().contains(&channel.id));
            let name = log.and_then(|log| log.name_when_deleted(channel.id));
            channel.name = name.unwrap_or_default().into();
        }
        // Without a name, we do not know more than that someone wrote in it.
        deleted.retain(|c| !c.name.is_empty() && !self.has_channel(c.id));
        Ok(deleted)
    }

    /// For tests: also those that are deleted or that a split left out.
    #[doc(hidden)]
    pub fn every_channel(&self) -> Result<Vec<ChannelId>, Error> {
        let mut all: BTreeSet<ChannelId> = self
            .db
            .prepare_cached("SELECT id FROM channels")?
            .query_map([], |r| r.get(0).map(ChannelId))?
            .collect::<Result<_, _>>()?;
        all.extend(self.channels().iter().map(|c| c.id));
        Ok(all.into_iter().collect())
    }

    /// Only this is checked here, since two people can still take the same name at once.
    fn check_name_is_free(&self, id: ChannelId, name: &str) -> Result<(), Error> {
        let same = |c: &&Channel| c.id != id && c.name.to_lowercase() == name.to_lowercase();
        match self.channels().iter().find(same) {
            Some(_) => Err(Error::NameTaken),
            None => Ok(()),
        }
    }

    fn set_channel(&mut self, id: ChannelId, name: &str) -> Result<(), Error> {
        self.check_name_is_free(id, name)?;
        let change = Change::SetChannel(Channel::text(id, name));
        self.commit(vec![change], &[], &BTreeSet::new())
    }

    pub fn make_channel(&mut self, name: &str) -> Result<ChannelId, Error> {
        let name = tidy_name(name);
        check_name(name)?;
        let id = ChannelId(random_id()?);
        self.set_channel(id, name)?;
        Ok(id)
    }

    pub fn rename_channel(&mut self, id: ChannelId, name: &str) -> Result<(), Error> {
        let name = tidy_name(name);
        let channel = self.roster().and_then(|r| r.channel(id));
        if channel.ok_or(Error::NoChannel)?.name == name {
            return Ok(());
        }
        check_name(name)?;
        self.set_channel(id, name)
    }

    /// Everyone's app keeps its messages for `KEEP_DELETED`, in case it is brought back.
    pub fn delete_channel(&mut self, id: ChannelId) -> Result<(), Error> {
        if !self.has_channel(id) {
            return Err(Error::NoChannel);
        }
        self.commit(vec![Change::DeleteChannel(id)], &[], &BTreeSet::new())
    }

    /// Brings a deleted channel back, with the messages that each device still has.
    pub fn restore_channel(&mut self, id: ChannelId) -> Result<(), Error> {
        let deleted = self.deleted_channels()?;
        let channel = deleted.iter().find(|c| c.id == id);
        self.set_channel(id, &channel.ok_or(Error::NoChannel)?.name)
    }

    /// Remembers what each channel is called, and since when one is gone.
    fn note_channels(&mut self) -> Result<(), Error> {
        let Some(log) = &self.log else { return Ok(()) };
        // Someone who joins first hears of all that happened before, such as long deleted channels.
        if self.channels_noted == Some(log.tip()) || !self.was_let_in() {
            return Ok(());
        }
        let channels = log.roster().channels();
        let known: Vec<([u8; 16], bool)> = self
            .db
            .prepare_cached("SELECT id, deleted IS NOT NULL FROM channels")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let tx = Nested::begin(&self.db)?;
        for channel in channels {
            tx.execute(
                "INSERT INTO channels VALUES (?1, ?2, NULL, NULL)
                 ON CONFLICT DO UPDATE SET name = excluded.name, deleted = NULL, unknown = NULL",
                params![channel.id.0, channel.name],
            )?;
        }
        let now = self.date()? as i64;
        for (id, deleted) in known {
            if !deleted && !channels.iter().any(|c| c.id.0 == id) {
                tx.execute(
                    "UPDATE channels SET deleted = ?2 WHERE id = ?1",
                    params![id, now],
                )?;
            }
        }
        tx.commit()?;
        self.channels_noted = Some(log.tip());
        Ok(())
    }

    /// Before any message is read, so that each goes to the right channel at once.
    fn sort_by_channel(&mut self) -> Result<(), Error> {
        let Some(log) = &self.log else { return Ok(()) };
        let version = (log.size(), log.tip());
        if self.channels_sorted == Some(version) {
            return Ok(());
        }
        let tx = Nested::begin(&self.db)?;
        let moved = sort_by_channel(&tx, self.me.id(), log)?;
        tx.commit()?;
        self.channels_sorted = Some(version);
        if moved {
            // One that they went back to may be gone since.
            self.channels_noted = None;
            self.events.push(Event::MembersChanged);
        }
        Ok(())
    }

    /// Whether `delete_when_due` may have something to do some day.
    pub fn has_something_to_delete(&self) -> bool {
        let deleted = "SELECT EXISTS (SELECT 1 FROM channels WHERE deleted IS NOT NULL)";
        let deleted = self.db.prepare_cached(deleted);
        let deleted = deleted.and_then(|mut q| q.query_row([], |r| r.get(0)));
        self.is_removed() || deleted.unwrap_or(false)
    }

    /// Deletes the messages of channels that were deleted before `limit`, for good.
    fn forget_channels(&mut self, limit: u64) -> Result<(), Error> {
        let old: Vec<ChannelId> = self
            .db
            .prepare_cached("SELECT id FROM channels WHERE deleted <= ?1")?
            .query_map([limit as i64], |r| r.get(0).map(ChannelId))?
            .collect::<Result<_, _>>()?;
        let old: Vec<_> = old.into_iter().filter(|c| !self.has_channel(*c)).collect();
        if old.is_empty() {
            return Ok(());
        }
        self.together(|engine| {
            let tx = Nested::begin(&engine.db)?;
            for channel in &old {
                // We keep what we sent in case someone asks for it again, but nobody needs this.
                tx.execute(
                    "DELETE FROM sent WHERE substr(message, 1, 18) IN (
                         SELECT substr(CAST(x'010601' || id AS BLOB), 1, 18)
                         FROM messages INDEXED BY messages_by_channel
                         WHERE channel = ?1 AND author = ?2)",
                    params![channel.0, engine.me.id().0],
                )?;
                // By tag, since there may be years of these from other channels.
                tx.execute(
                    "DELETE FROM follows WHERE tag IN (SELECT tag FROM messages WHERE channel = ?1)",
                    [channel.0],
                )?;
                tx.execute("DELETE FROM messages WHERE channel = ?1", [channel.0])?;
                for name in [read_mark(*channel), muted_mark(*channel)] {
                    tx.execute("DELETE FROM meta WHERE name = ?1", [name])?;
                }
                tx.execute("DELETE FROM channels WHERE id = ?1", [channel.0])?;
            }
            // Including what only a newer version could show. One at a time, since it can be a lot.
            let newer: Vec<i64> = tx
                .prepare("SELECT seq FROM posts INDEXED BY posts_newer WHERE newer IS NOT NULL")?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for seq in newer {
                let find = "SELECT newer FROM posts WHERE seq = ?1";
                let plain: Vec<u8> = tx.prepare_cached(find)?.query_row([seq], |r| r.get(0))?;
                let Some(Shown { channel, .. }) = label(&plain) else {
                    continue;
                };
                // It may be shown in the first one.
                if old.contains(&channel) && shown_in(&tx, channel)? == channel {
                    tx.execute("UPDATE posts SET newer = NULL WHERE seq = ?1", [seq])?;
                }
            }
            tx.commit()?;
            // What the app shows about channels has changed.
            engine.events.push(Event::MembersChanged);
            Ok(())
        })
    }

    fn commit(
        &mut self,
        changes: Vec<Change>,
        newcomers: &[Newcomer],
        used_invites: &BTreeSet<[u8; 32]>,
    ) -> Result<(), Error> {
        let result = self.commit_part(changes, newcomers, used_invites);
        self.note_members(&result);
        result
    }

    /// Whoever calls this also calls `note_members`.
    fn commit_part(
        &mut self,
        changes: Vec<Change>,
        newcomers: &[Newcomer],
        used_invites: &BTreeSet<[u8; 32]>,
    ) -> Result<(), Error> {
        self.together(|engine| {
            let result = engine.try_commit(changes, newcomers, used_invites);
            if result.is_err() {
                engine.reload()?;
            }
            result?;
            engine.settle()
        })
    }

    fn try_commit(
        &mut self,
        changes: Vec<Change>,
        newcomers: &[Newcomer],
        used_invites: &BTreeSet<[u8; 32]>,
    ) -> Result<(), Error> {
        self.check_may_encrypt()?;
        let (now, date, trusted) = (self.now(), self.date()?, self.trusted()?);
        let recent = self.trusted_date()?;
        // An admin can sign two steps, so that everyone follows the one that loses. Or one that
        // nobody can use. Neither may keep the owner from acting on them.
        let undoes = self
            .held_up_by()
            .iter()
            .any(|who| takes_power_from(*who, &changes));
        let log = self.log.as_mut().ok_or(Error::NotMember)?;
        let at = self.position.ok_or(Error::NotMember)?;
        let group = self.group.as_mut().ok_or(Error::NotMember)?;
        let roster = log.roster_at(at).ok_or(Error::NotMember)?;
        // Normally we build on the latest step. If that step is unusable, someone who outranks
        // its author may replace it.
        let path = log.winning_path();
        let index = path.iter().position(|p| *p == at);
        if index.is_none() && !undoes {
            return Err(Error::Behind);
        }
        if let Some(next) = index.and_then(|i| path.get(i + 1)).filter(|_| !undoes) {
            let author = log.get(*next).ok_or(Error::Damaged)?.header.author;
            if !self.broken.contains(next) || roster.rank(self.me.id()) >= roster.rank(author) {
                return Err(Error::Behind);
            }
        }
        // Someone we let in may have been removed on a version that lost, before this.
        let mut changes = changes;
        for n in 0..changes.len() {
            if let Change::Add(id) = changes[n] {
                changes.extend(log.forgives(id));
            }
        }
        // Check permission before touching any keys.
        let after = roster.apply(&Header::child(at, self.me.id(), changes.clone(), [0; 32]))?;
        log.check_requests(at, &changes, &self.check)?;
        if !log.may_add(self.me.id()) {
            return Err(InsertError::Ignored.into());
        }
        if !log.may_override(self.me.id(), &changes) {
            return Err(Error::NeedsUpdate);
        }

        let tx = Nested::begin(&self.db)?;
        count_encryption(&tx)?;
        let payload = group
            .commit(
                &mls(&tx)?,
                &self.me,
                at,
                &changes,
                newcomers,
                after.members(),
            )?
            .encode();
        let header = Header::child(at, self.me.id(), changes.clone(), Payload::hash(&payload));
        let signed = self.me.sign_header(header)?;
        let id = signed.header.id();
        save_step(&tx, id, &signed.encode(), Some(&payload))?;
        let added = changes.iter().any(|c| matches!(c, Change::Add(_)));
        epoch_ended(&tx, date)?;
        if brings_back(log, &signed.header) {
            ask_whoever_is_back(&tx, recent)?;
        }
        forget_old_keys(&tx, group, trusted)?;
        save_position(&tx, id, group)?;
        if changes.iter().any(|c| c.taken_out().is_some()) {
            cancel_invites(&tx, now)?;
        }
        for change in &changes {
            if let Some(who) = change.taken_out() {
                tx.execute(
                    "INSERT OR REPLACE INTO to_tell (member, since, next) VALUES (?1, ?2, ?3)",
                    params![who.0, date as i64, (now + FIRST_KNOCK) as i64],
                )?;
            }
        }
        for fingerprint in used_invites {
            tx.execute("DELETE FROM invites WHERE fingerprint = ?1", [fingerprint])?;
        }
        tx.commit()?;
        self.outbox.push(Item::Step {
            signed: signed.encode(),
            payload: Some(payload),
        });
        log.insert(signed, &self.check)?;
        self.position = Some(id);
        self.events.push(Event::MembersChanged);
        if added {
            self.announce()?;
        }
        Ok(())
    }

    // Messages

    /// Sends to the first channel.
    pub fn send(&mut self, text: &str) -> Result<(), Error> {
        self.send_to(ChannelId::GENERAL, text, Instant::now())
    }

    /// `started` is when the person sent it, for `/stats`.
    pub fn send_to(
        &mut self,
        channel: ChannelId,
        text: &str,
        started: Instant,
    ) -> Result<(), Error> {
        self.answer(channel, text, None, started)
    }

    /// Sends a message that answers the one with number `to`, if any, which must be in the same
    /// channel. It names every member whose `show::mention` is in the text.
    pub fn answer(
        &mut self,
        channel: ChannelId,
        text: &str,
        to: Option<i64>,
        started: Instant,
    ) -> Result<(), Error> {
        if text.is_empty() || text.len() > MAX_TEXT {
            return Err(Error::BadLength);
        }
        self.get_in_step()?;
        self.check_may_encrypt()?;
        if !self.is_current() {
            return Err(self.why_not_current());
        }
        if !self.has_channel(channel) {
            return Err(Error::NoChannel);
        }
        let find = "SELECT tag FROM messages WHERE seq = ?1 AND channel = ?2";
        let to = match to {
            Some(number) => {
                let mut find = self.db.prepare_cached(find)?;
                let tag = find.query_row(params![number, channel.0], |r| r.get(0).map(Tag));
                Some(tag.optional()?.ok_or(Error::NoMessage)?)
            }
            None => None,
        };
        let mentions = self.roster().map(|r| named_in(text, r.members()));
        let more = (to, mentions.unwrap_or_default());
        let seen = match order::seen(&self.db, self.me())? {
            None => meta_number(&self.db, INVITED)?,
            seen => seen,
        };
        let after = order::newest(&self.db, channel)?;
        let id = self.send_text(channel, self.now(), seen, after, text, more)?;
        self.timings.sent(id, started);
        Ok(())
    }

    /// Returns the message's ID.
    fn send_text(
        &mut self,
        channel: ChannelId,
        sent: u64,
        seen: Option<u64>,
        after: Vec<Tag>,
        text: &str,
        more: More,
    ) -> Result<[u8; 16], Error> {
        let plain = channel == ChannelId::GENERAL && more == More::default();
        let (replies_to, mentions) = more.clone();
        let mut said = Said {
            label: None,
            channel,
            replies_to,
            mentions,
            salt: random_id()?,
        };
        let id = if plain { random_id()? } else { said.id() };
        let text = Text {
            id,
            sent,
            seen,
            after,
            text: text.into(),
        };
        said.label = Some(text.clone());
        let content = match plain {
            true => Content::Text(text.clone()),
            false => Content::Said(said),
        };
        let message = Shown {
            text,
            plain,
            channel,
            partly: false,
            more: (more != More::default()).then(|| encode(&more)),
        };
        let (me, arrived) = (self.me(), self.date()?);
        self.post(&pack(&content), |tx| {
            let channel = shown_in(tx, message.channel)?;
            add_message(tx, me, me, &message, &channel, arrived)?;
            Ok(())
        })?;
        Ok(id)
    }

    /// For tests: sends a message with any time at all. An `altered` app also hides what it has seen.
    #[doc(hidden)]
    pub fn send_strange(
        &mut self,
        channel: ChannelId,
        text: &str,
        sent: u64,
        altered: bool,
    ) -> Result<(), Error> {
        self.check_may_encrypt()?;
        if !self.is_current() {
            return Err(self.why_not_current());
        }
        let (seen, after) = match altered {
            true => (Some(0), Vec::new()),
            false => (
                order::seen(&self.db, self.me())?,
                order::newest(&self.db, channel)?,
            ),
        };
        self.send_text(channel, sent, seen, after, text, More::default())?;
        Ok(())
    }

    /// For tests: sends a message that names anyone and answers anything at all, as an altered app
    /// could.
    #[doc(hidden)]
    pub fn send_with_more(
        &mut self,
        channel: ChannelId,
        text: &str,
        replies_to: Option<Tag>,
        mentions: Vec<MemberId>,
    ) -> Result<(), Error> {
        let mut said = Said {
            label: None,
            channel,
            replies_to,
            mentions,
            salt: random_id()?,
        };
        said.label = Some(Text {
            id: said.id(),
            sent: self.now(),
            seen: None,
            after: order::newest(&self.db, channel)?,
            text: text.into(),
        });
        self.post(&pack(&Content::Said(said)), |_| Ok(()))
    }

    /// For tests: what others call the last message in a channel.
    #[doc(hidden)]
    pub fn last_tag(&self, channel: ChannelId) -> Result<Option<Tag>, Error> {
        Ok(order::newest(&self.db, channel)?.pop())
    }

    /// For tests: how many of our messages nobody has followed yet.
    #[doc(hidden)]
    pub fn loose_ends(&self) -> Result<usize, Error> {
        Ok(self
            .db
            .query_row("SELECT count(*) FROM messages WHERE newest = 1", [], |r| {
                r.get::<_, i64>(0)
            })? as usize)
    }

    /// Whether we are out of the group only because we were added on a version of the log that lost.
    /// An admin's app adds us back by itself, and a new invite would not work.
    pub fn will_be_added_back(&self) -> bool {
        let me = self.me();
        !self.is_member(me) && self.will_be_back().contains(&me)
    }

    /// Trying again only helps if we are still in the group, or an admin's app will add us back.
    fn why_not_current(&self) -> Error {
        match &self.log {
            None => Error::NotMember,
            Some(_) if self.stopped().is_some() => Error::Stopped,
            Some(_) if self.has_left() => Error::Left,
            Some(_) if self.cannot_follow().is_some() => Error::NeedsUpdate,
            Some(_) if self.is_member(self.me()) || self.will_be_added_back() => Error::Behind,
            Some(_) => Error::Removed,
        }
    }

    fn post(
        &mut self,
        content: &[u8],
        also: impl FnOnce(&Connection) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.check_may_encrypt()?;
        let now = self.date()?;
        let step = self.position.ok_or(Error::NotMember)?;
        let group = self.group.as_mut().ok_or(Error::NotMember)?;
        let tx = Nested::begin(&self.db)?;
        let result = write_post(&tx, &self.me, group, step, content, now)
            .and_then(|item| also(&tx).map(|()| item))
            .and_then(|item| tx.commit().map(|()| item).map_err(Error::from));
        match result {
            Ok(item) => self.outbox.push(item),
            Err(e) => {
                self.reload()?;
                return Err(e);
            }
        }
        Ok(())
    }

    /// Everything in the first channel, in the order to show it.
    pub fn messages(&self) -> Result<Vec<Message>, Error> {
        self.messages_in(ChannelId::GENERAL)
    }

    pub fn messages_in(&self, channel: ChannelId) -> Result<Vec<Message>, Error> {
        Ok(self.page(channel, None, usize::MAX, 0)?.messages)
    }

    /// Reads up to `before` messages in a channel before number `around`, then that one and up to `after` more.
    /// Without `around`, reads the last `before` messages.
    pub fn page(
        &self,
        channel: ChannelId,
        around: Option<i64>,
        before: usize,
        after: usize,
    ) -> Result<Page, Error> {
        let Some(part) = order::part(&self.db, channel, around, before, after)? else {
            return Ok(Page::default());
        };
        const SENT_ONCE: i64 = 1;
        const CARRIED: i64 = 2;
        let given_up = self.given_up()?;
        let start = part.first;
        let limit = i64::try_from(part.length).unwrap_or(i64::MAX);
        let found: Vec<(Message, Option<Tag>)> = self
            .db
            .prepare_cached(
                "SELECT author, sent, text, held, seq, arrived, late,
                     iif(author = ?5 AND held = 0, (
                         SELECT max(iif(body IS NULL, ?8, ?9))
                         FROM sent JOIN posts ON posts.id = sent.post
                         WHERE substr(message, 1, 18) IN (
                             CAST(x'0100' || messages.id AS BLOB),
                             substr(CAST(x'010601' || messages.id AS BLOB), 1, 18))), NULL),
                     partly, more, for_me
                 FROM messages
                 WHERE channel = ?7 AND (at, turn, sent, tag) >= (?1, ?2, ?3, ?4)
                 ORDER BY at, turn, sent, tag LIMIT ?6",
            )?
            // Looking the place up inside the query would make it read every message with that time.
            .query_map(
                params![
                    start.at,
                    start.turn,
                    start.sent,
                    start.tag.0,
                    self.me().0,
                    limit.saturating_add(1),
                    channel.0,
                    SENT_ONCE,
                    CARRIED
                ],
                |r| {
                    let number = r.get(4)?;
                    let copy: Option<i64> = r.get(7)?;
                    let (answers, mentions) = read_more(r.get(9)?);
                    let message = Message {
                        number,
                        channel,
                        author: MemberId(r.get(0)?),
                        sent: r.get::<_, i64>(1)? as u64,
                        arrived: r.get::<_, i64>(5)? as u64,
                        late: r.get::<_, i64>(6)? != 0,
                        text: r.get(2)?,
                        held: r.get(3)?,
                        // What was given up may still be sent again to someone who asks for it.
                        carried: copy == Some(CARRIED)
                            || copy == Some(SENT_ONCE) && !given_up.covers(number),
                        partly: r.get(8)?,
                        mentions,
                        answers: None,
                        for_me: ForMe::read(r.get(10)?),
                    };
                    Ok((message, answers))
                },
            )?
            .collect::<Result<_, _>>()?;
        let mut messages = Vec::with_capacity(found.len());
        for (mut message, to) in found {
            message.answers = to.map(|tag| answered(&self.db, channel, tag)).transpose()?;
            messages.push(message);
        }
        let newer = messages.len() > part.length;
        messages.truncate(part.length);
        Ok(Page {
            messages,
            older: part.older,
            newer,
        })
    }

    pub fn unseen_late(&self, channel: ChannelId) -> Result<Option<Late>, Error> {
        let first = self
            .db
            .prepare_cached(
                "SELECT seq FROM messages WHERE late = 1 AND channel = ?1
                 ORDER BY at, turn, sent, tag LIMIT 1",
            )?
            .query_row([channel.0], |r| r.get(0))
            .optional()?;
        let Some(first) = first else { return Ok(None) };
        let late = self
            .db
            .prepare_cached(
                "SELECT count(*), max(seq) FROM messages WHERE late = 1 AND channel = ?1",
            )?
            .query_row([channel.0], |r| {
                Ok(Late {
                    count: r.get::<_, i64>(0)? as u64,
                    first,
                    last: r.get(1)?,
                })
            })?;
        Ok(Some(late))
    }

    /// The person has been told about every late message in a channel up to number `last`.
    pub fn saw_late(&mut self, channel: ChannelId, last: i64) -> Result<(), Error> {
        self.get_in_step()?;
        self.db.execute(
            "UPDATE messages INDEXED BY messages_late SET late = 2
             WHERE late = 1 AND channel = ?1 AND seq <= ?2",
            params![channel.0, last],
        )?;
        Ok(())
    }

    /// Profiles from before this was saved: whatever they already have counts as read.
    fn start_counting_new(&mut self) -> Result<(), Error> {
        if meta(&self.db, READ_TO)?.is_none() {
            set_meta(&self.db, READ_TO, &self.had.to_le_bytes())?;
        }
        Ok(())
    }

    /// The number of the last message to arrive, or 0.
    fn last_number(&self) -> Result<i64, Error> {
        let last = "SELECT coalesce(max(seq), 0) FROM messages";
        Ok(self.db.prepare_cached(last)?.query_row([], |r| r.get(0))?)
    }

    /// The person has read every message in a channel up to this number.
    pub fn read(&self, channel: ChannelId) -> Result<i64, Error> {
        match meta_number(&self.db, &read_mark(channel))? {
            Some(number) => Ok(number as i64),
            None if channel == ChannelId::GENERAL => Ok(self.had),
            None => Ok(0),
        }
    }

    /// What the person has not read yet in a channel. Counts those further down than message number `than`.
    ///
    /// It goes by when they arrived here, or a message from someone who was offline could hide others.
    pub fn news(&self, channel: ChannelId, than: Option<i64>) -> Result<Option<News>, Error> {
        self.news_after(channel, self.read(channel)?, than)
    }

    /// The same, for someone who has read every message up to number `read`.
    pub fn news_after(
        &self,
        channel: ChannelId,
        read: i64,
        than: Option<i64>,
    ) -> Result<Option<News>, Error> {
        let me = self.me().0;
        // Going by number, it looks only at what came since. Another index would read years of them.
        let first = self
            .db
            .prepare_cached(
                "SELECT seq FROM messages INDEXED BY messages_by_channel
                 WHERE channel = ?3 AND seq > ?1 AND author != ?2 AND late = 0
                 ORDER BY at, turn, sent, tag LIMIT 1",
            )?
            .query_row(params![read, me, channel.0], |r| r.get(0))
            .optional()?;
        let Some(first) = first else {
            return Ok(None);
        };
        let (last, below, count) = self
            .db
            .prepare_cached(
                "SELECT max(m.seq), count(p.seq), count(*)
                 FROM messages m INDEXED BY messages_by_channel LEFT JOIN messages p
                 ON p.seq = ?3 AND p.channel = m.channel
                 AND (m.at, m.turn, m.sent, m.tag) > (p.at, p.turn, p.sent, p.tag)
                 WHERE m.channel = ?4 AND m.seq > ?1 AND m.author != ?2 AND m.late = 0",
            )?
            .query_row(params![read, me, than, channel.0], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
            })?;
        Ok(Some(News {
            first,
            last,
            below: below as u64,
            count: count as u64,
        }))
    }

    /// The last of the messages in a channel that `news` is about, and how many there are. Quick, so
    /// it can be asked for every channel each time anything happens.
    pub fn count_news(&self, channel: ChannelId) -> Result<Option<(i64, u64)>, Error> {
        let (last, count): (Option<i64>, i64) = self
            .db
            .prepare_cached(
                "SELECT max(seq), count(*) FROM messages INDEXED BY messages_by_channel
                 WHERE channel = ?1 AND seq > ?2 AND late = 0 AND author != ?3",
            )?
            .query_row(params![channel.0, self.read(channel)?, self.me().0], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        Ok(last.map(|last| (last, count as u64)))
    }

    /// What the person has not read yet, or not been shown if it is late, and is for them: the number of
    /// the last one, and how many there are. As quick as `count_news`.
    pub fn count_for_me(&self, channel: ChannelId) -> Result<Option<(i64, u64)>, Error> {
        let (last, count): (Option<i64>, i64) = self
            .db
            .prepare_cached(
                "SELECT max(seq), count(*) FROM (
                     SELECT seq FROM messages INDEXED BY messages_for_me
                     WHERE channel = ?1 AND for_me > 0 AND seq > ?2 AND late = 0
                     UNION ALL
                     SELECT seq FROM messages INDEXED BY messages_late
                     WHERE channel = ?1 AND for_me > 0 AND late = 1)",
            )?
            .query_row(params![channel.0, self.read(channel)?], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        Ok(last.map(|last| (last, count as u64)))
    }

    /// Whether the person wants to hear only of what is for them in this channel.
    pub fn is_muted(&self, channel: ChannelId) -> Result<bool, Error> {
        Ok(meta(&self.db, &muted_mark(channel))?.is_some())
    }

    /// Nobody else is told.
    pub fn mute(&mut self, channel: ChannelId, muted: bool) -> Result<(), Error> {
        self.get_in_step()?;
        if !self.has_channel(channel) {
            return Err(Error::NoChannel);
        }
        if muted {
            return set_meta(&self.db, &muted_mark(channel), &[1]);
        }
        self.db
            .execute("DELETE FROM meta WHERE name = ?1", [muted_mark(channel)])?;
        Ok(())
    }

    /// The person has read every message in a channel up to number `last`. This never goes back.
    pub fn read_up_to(&mut self, channel: ChannelId, last: i64) -> Result<(), Error> {
        self.get_in_step()?;
        let last = last.min(self.last_number()?);
        if self.has_channel(channel) && last > self.read(channel)? {
            set_meta(&self.db, &read_mark(channel), &last.to_le_bytes())?;
        }
        Ok(())
    }

    /// What the app saved with `save_settings`.
    pub fn settings(&self) -> Result<Option<Vec<u8>>, Error> {
        meta(&self.db, SETTINGS)
    }

    pub fn save_settings(&mut self, settings: &[u8]) -> Result<(), Error> {
        self.get_in_step()?;
        set_meta(&self.db, SETTINGS, settings)
    }

    /// What the app saved with `save_emoji`.
    pub fn emoji(&self) -> Result<Option<Vec<u8>>, Error> {
        meta(&self.db, EMOJI)
    }

    pub fn save_emoji(&mut self, emoji: &[u8]) -> Result<(), Error> {
        self.get_in_step()?;
        set_meta(&self.db, EMOJI, emoji)
    }

    /// What the app saved with `save_place`.
    pub fn place(&self) -> Result<Option<Vec<u8>>, Error> {
        meta(&self.db, PLACE)
    }

    pub fn save_place(&mut self, place: &[u8]) -> Result<(), Error> {
        self.get_in_step()?;
        set_meta(&self.db, PLACE, place)
    }

    /// Members who sent something that only a newer version of the app understands.
    pub fn needs_update_for(&self) -> Result<Vec<MemberId>, Error> {
        let mut who: Vec<MemberId> = self
            .db
            .prepare_cached("SELECT DISTINCT author FROM posts WHERE newer IS NOT NULL")?
            .query_map([], |r| r.get(0).map(MemberId))?
            .collect::<Result<_, _>>()?;
        who.retain(|id| self.is_member(*id));
        Ok(who)
    }

    /// Reads what an older version of this app saved without understanding it.
    fn read_newer(&mut self) -> Result<(), Error> {
        let saved: Vec<(i64, [u8; 32], Vec<u8>, i64)> = self
            .db
            .prepare(
                "SELECT seq, author, newer, received FROM posts INDEXED BY posts_newer
                 WHERE newer IS NOT NULL ORDER BY seq",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        let now = self.date()?;
        let understood = [CONTENT_VERSION, KINDS];
        let updated = meta(&self.db, UNDERSTOOD)?.as_deref() != Some(&understood);
        if updated {
            set_meta(&self.db, UNDERSTOOD, &understood)?;
        }
        for (seq, author, plain, received) in saved {
            if plain.is_empty() {
                // There was no room for it. Its author may still be able to send it again, but until
                // an update there would be no more use for it than before.
                if !updated {
                    continue;
                }
                self.db.execute(
                    "UPDATE posts SET newer = NULL, state = ?2 WHERE seq = ?1",
                    params![seq, UNREADABLE],
                )?;
                continue;
            }
            let content = unpack(&plain);
            if content == Err(Unusable::Newer) {
                continue;
            }
            self.db
                .execute("UPDATE posts SET newer = NULL WHERE seq = ?1", [seq])?;
            // Whoever asked for something that long ago has it by now, or has asked again.
            let request = matches!(
                content,
                Ok(Content::Missing(_) | Content::MissingAgain { .. })
            );
            if request && received < now.saturating_sub(CARRY_SECONDS) as i64 {
                continue;
            }
            if let Ok(content) = content {
                let new = act_on(&self.db, self.me.id(), MemberId(author), content, now)?;
                self.events.extend(new.map(Event::Message));
            }
        }
        Ok(())
    }

    /// Another member says they stored this post. `at` is when we heard, and `connected` when the
    /// connection that brought it was made. They are only for `/stats`. Returns whether it is the
    /// first to say so.
    pub fn confirm(
        &mut self,
        post: PostId,
        at: Instant,
        connected: Instant,
    ) -> Result<bool, Error> {
        let Some(message) = self.mark_held(post)? else {
            return Ok(false);
        };
        self.timings.confirmed(message, at, connected);
        self.events.push(Event::StatusChanged);
        Ok(true)
    }

    /// How fast our messages were confirmed since we started.
    pub fn confirmations(&self) -> Confirmations {
        self.timings.summary()
    }

    /// Returns the message's ID if nobody had confirmed it before.
    fn mark_held(&mut self, post: PostId) -> Result<Option<[u8; 16]>, Error> {
        let found: Option<(Vec<u8>, [u8; 32])> = self
            .db
            .query_row(
                "SELECT message, step FROM sent WHERE post = ?1",
                [post.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((content, step)) = found else {
            return Ok(None);
        };
        let content = unpack(&content).ok();
        let Some(Text { id, .. }) = content.as_ref().and_then(Content::text) else {
            return Ok(None);
        };
        // Every member confirms, but only the first one changes anything.
        let message = params![self.me().0, id];
        let waiting: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE author = ?1 AND id = ?2 AND held = 0)",
            message,
            |r| r.get(0),
        )?;
        // Whoever read it on a losing version may be the only one who ever will.
        if waiting && self.reach().contains(&HeaderId(step)) {
            self.db.execute(
                "UPDATE messages SET held = 1 WHERE author = ?1 AND id = ?2",
                message,
            )?;
            return Ok(Some(*id));
        }
        Ok(None)
    }

    // Contacts

    /// Tells the engine where this device can be reached, so it can tell other members.
    pub fn is_online(&self) -> bool {
        self.address.is_some()
    }

    pub fn set_address(
        &mut self,
        relay_only_endpoint: [u8; 32],
        relay: String,
    ) -> Result<(), Error> {
        self.get_in_step()?;
        if self.address.is_none() {
            self.events.push(Event::Online);
        }
        self.address = Some((relay_only_endpoint, relay));
        if self.is_current() {
            self.announce()
        } else {
            Ok(())
        }
    }

    fn announce(&mut self) -> Result<(), Error> {
        let Some((endpoint, relay)) = self.address.clone() else {
            return Ok(());
        };
        // The same words each time we say the same, so that it counts as one message.
        let last = match meta(&self.db, ANNOUNCED)?.map(|b| unpack(&b)) {
            Some(Ok(Content::Presence {
                endpoint: old_endpoint,
                relay: old_relay,
                since,
            })) => Some((since, old_endpoint == endpoint && old_relay == relay)),
            _ => None,
        };
        // If the group changed so that nobody can use what we signed, they need a later one.
        let signed = self.signed_address()?;
        let last = last.map(|(since, same)| (since, same && signed.is_some()));
        let since = match last {
            Some((since, true)) => since,
            // Even if our clock was ahead then.
            Some((since, false)) => self.now().max(since.saturating_add(1)),
            None => self.now(),
        };
        let content = pack(&Content::Presence {
            endpoint,
            relay: relay.clone(),
            since,
        });
        let signed = match signed.filter(|s| s.address.since == since) {
            Some(signed) => signed,
            None => self.me.sign_address(Address {
                endpoint,
                relay,
                since,
                step: self.position.ok_or(Error::NotMember)?,
            })?,
        };
        let me = self.me();
        self.post(&content, |tx| {
            save_signed_address(tx, me, &signed)?;
            set_meta(tx, ANNOUNCED, &content)
        })?;
        self.announced = self.outbox.last().and_then(Item::post_id);
        self.outbox.push(Item::Address(signed));
        self.tell_name()?;
        self.tell_picture()
    }

    /// The latest address we have of everyone who is or was a member, for tests.
    #[doc(hidden)]
    pub fn contacts(&self) -> Result<Vec<Contact>, Error> {
        let all: Vec<Contact> = self
            .db
            .prepare("SELECT member, endpoint, relay FROM contacts WHERE endpoint IS NOT NULL")?
            .query_map([], |r| {
                Ok(Contact {
                    member: MemberId(r.get(0)?),
                    endpoint: r.get(1)?,
                    relay: r.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        // While joining there is no roster yet, and the only contact is the inviter.
        let known = self.roster().is_some();
        Ok(all
            .into_iter()
            .filter(|c| !known || self.was_ever_member(c.member))
            .collect())
    }

    pub fn save_contact(&mut self, c: &Contact) -> Result<(), Error> {
        let find = "SELECT since FROM contacts WHERE member = ?1";
        let since: Option<i64> = self
            .db
            .query_row(find, [c.member.0], |r| r.get(0))
            .optional()?;
        let since = since.unwrap_or(0) as u64;
        // They see ours when we connect, and may not be in the group we end up in.
        add_to_known(&self.db, &[c.member].into())?;
        save_address(&self.db, c.member, &c.endpoint, &c.relay, since)
    }

    /// Records that the safety numbers matched.
    pub fn set_verified(&mut self, member: MemberId, verified: bool) -> Result<(), Error> {
        self.db.execute(
            "INSERT INTO contacts (member, verified) VALUES (?1, ?2)
             ON CONFLICT (member) DO UPDATE SET verified = ?2",
            params![member.0, verified],
        )?;
        Ok(())
    }

    /// A private nickname, never sent to anyone.
    pub fn set_name(&mut self, member: MemberId, name: &str) -> Result<(), Error> {
        self.db.execute(
            "INSERT INTO contacts (member, name) VALUES (?1, ?2)
             ON CONFLICT (member) DO UPDATE SET name = ?2",
            params![member.0, name],
        )?;
        Ok(())
    }

    pub fn name(&self, member: MemberId) -> Result<Option<String>, Error> {
        let found = self
            .db
            .query_row(
                "SELECT name FROM contacts WHERE member = ?1",
                [member.0],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.flatten())
    }

    /// What we call everyone we have named. Quicker than asking for many of them one by one.
    pub fn names(&self) -> Result<BTreeMap<MemberId, String>, Error> {
        let find = "SELECT member, name FROM contacts WHERE name IS NOT NULL";
        let mut find = self.db.prepare_cached(find)?;
        let names = find.query_map([], |r| Ok((MemberId(r.get(0)?), r.get(1)?)))?;
        Ok(names.collect::<Result<_, _>>()?)
    }

    /// Those who are no longer in the group, but whose messages we still have, or who invited someone
    /// who is still in it.
    pub fn people_who_left(&self) -> Result<Vec<MemberId>, Error> {
        // Goes from one author to the next, without reading all of their messages.
        let find = "WITH RECURSIVE authors (who) AS (
                        SELECT min(author) FROM messages
                        UNION ALL
                        SELECT (SELECT min(author) FROM messages WHERE author > who)
                        FROM authors WHERE who IS NOT NULL
                    )
                    SELECT who FROM authors WHERE who IS NOT NULL";
        let mut find = self.db.prepare_cached(find)?;
        let authors = find.query_map([], |r| Ok(MemberId(r.get(0)?)))?;
        let authors: Vec<_> = authors.collect::<Result<_, _>>()?;
        let invited = self.inviters();
        let invited = invited.iter().filter(|(id, _)| self.is_member(**id));
        let all: BTreeSet<_> = authors
            .into_iter()
            .chain(invited.map(|(_, by)| *by))
            .collect();
        let left = |id: &MemberId| *id != self.me() && !self.is_member(*id);
        Ok(all.into_iter().filter(left).collect())
    }

    /// What we want to be called, if we chose that.
    pub fn my_name(&self) -> Result<Option<String>, Error> {
        Ok(self.chosen_name()?.map(|(name, _)| name))
    }

    fn chosen_name(&self) -> Result<Option<(String, u64)>, Error> {
        let saved = meta(&self.db, MY_NAME)?;
        let read = saved.map(|bytes| postcard::from_bytes(&bytes).map_err(|_| Error::Damaged));
        read.transpose()
    }

    /// What everyone in our group should call us, in this one and the next.
    pub fn set_my_name(&mut self, name: &str) -> Result<(), Error> {
        let name = name.trim();
        if !is_person_name(name) {
            return Err(Error::BadName);
        }
        let last = self.chosen_name()?;
        if last.as_ref().is_some_and(|(last, _)| last == name) {
            return Ok(());
        }
        // Even if our clock was ahead then.
        let after = last.map_or(0, |(_, since)| since.saturating_add(1));
        let chosen = (name, self.now().max(after));
        self.together(|engine| {
            set_meta(&engine.db, MY_NAME, &encode(&chosen))?;
            if meta_number(&engine.db, KEEP_MY_NAME)?.is_some() {
                let times = u64::from(CORRECTIONS);
                set_meta(&engine.db, KEEP_MY_NAME, &times.to_le_bytes())?;
            }
            engine.tell_name()
        })
    }

    /// Signs our name for this group and passes it on, unless we did already and others can use that.
    fn tell_name(&mut self) -> Result<(), Error> {
        let (Some((text, mut since)), Some(community), Some(step)) = (
            self.chosen_name()?,
            self.log.as_ref().map(Log::community),
            self.position,
        ) else {
            return Ok(());
        };
        let me = self.me();
        if !self.is_member(me) || self.stopped().is_some() {
            return Ok(());
        }
        let find = "SELECT record FROM signed_names WHERE member = ?1";
        let saved: Option<Vec<u8>> = self.db.query_row(find, [me.0], |r| r.get(0)).optional()?;
        if let Some(saved) = saved {
            let saved: SignedName = postcard::from_bytes(&saved).map_err(|_| Error::Damaged)?;
            if saved.name.since == since {
                if self.reach().contains(&saved.name.step) {
                    return Ok(());
                }
                // Some may have it already, and would ignore another one with the same date.
                since = self.now().max(since.saturating_add(1));
            }
        }
        let chosen = encode(&(&text, since));
        let signed = self.me.sign_name(Name {
            community,
            text,
            since,
            step,
        })?;
        let tx = Nested::begin(&self.db)?;
        set_meta(&tx, MY_NAME, &chosen)?;
        save_signed_name(&tx, me, &signed)?;
        tx.commit()?;
        self.outbox.push(Item::Name(signed));
        Ok(())
    }

    /// Whether we were at this step before we were let back in with an old copy of the profile.
    fn is_from_before_we_were_back(&self, step: HeaderId) -> Result<bool, Error> {
        let Some(back) = meta(&self.db, BACK_AT)? else {
            return Ok(true);
        };
        let back = HeaderId(back.try_into().map_err(|_| Error::Damaged)?);
        let log = self.log.as_ref();
        Ok(log.is_some_and(|log| log.ancestors(back).skip(1).any(|id| id == step)))
    }

    /// What a member wants to be called, from them or someone else.
    fn receive_name(&mut self, signed: SignedName) -> Result<(), Error> {
        let (member, name) = (signed.member(), &signed.name);
        if self.log.as_ref().map(Log::community) != Some(name.community)
            || !self.is_member(member)
            || i64::try_from(name.since).is_err()
            || !is_person_name(&name.text)
            || !self.reach().contains(&name.step)
        {
            return Ok(());
        }
        let known = self.name_dates()?.get(&member).copied();
        let known = match member == self.me() {
            true => known.max(self.chosen_name()?.map(|(_, since)| since)),
            false => known,
        };
        if known.is_some_and(|since| since >= name.since) || !self.check.check_name(&signed) {
            return Ok(());
        }
        let now = self.now();
        if !is_within(&mut self.renames, member, now, MAX_RENAMES) {
            self.ask_in_an_hour(now);
            return Ok(());
        }
        if member == self.me()
            && let Some((text, _)) = self.chosen_name()?
            && let Some(times @ 1..) = meta_number(&self.db, KEEP_MY_NAME)?
            && name.since < i64::MAX as u64
            && self.is_from_before_we_were_back(name.step)?
        {
            // We chose ours later, whatever the dates say. Not for ever, or two copies of one profile
            // would go on and on.
            let ours = (text, now.max(name.since.saturating_add(1)));
            return self.together(|engine| {
                set_meta(&engine.db, KEEP_MY_NAME, &(times - 1).to_le_bytes())?;
                set_meta(&engine.db, MY_NAME, &encode(&ours))?;
                engine.tell_name()
            });
        }
        let tx = Nested::begin(&self.db)?;
        if member == self.me.id() {
            // We chose it after this copy of the profile was made.
            set_meta(&tx, MY_NAME, &encode(&(&name.text, name.since)))?;
        }
        save_signed_name(&tx, member, &signed)?;
        tx.commit()?;
        self.outbox.push(Item::Name(signed));
        self.events.push(Event::MembersChanged);
        Ok(())
    }

    /// We left out a name or picture since its owner sent too many, and it may be their last one.
    fn ask_in_an_hour(&mut self, now: u64) {
        self.left_out_until.get_or_insert(now + 60 * 60);
    }

    /// How new the name is that we have of each member.
    pub fn name_dates(&self) -> Result<BTreeMap<MemberId, u64>, Error> {
        let mut find = self
            .db
            .prepare_cached("SELECT member, since FROM signed_names")?;
        let all = find.query_map([], |r| {
            Ok((MemberId(r.get(0)?), r.get::<_, i64>(1)? as u64))
        })?;
        let all: Vec<_> = all.collect::<Result<_, _>>()?;
        Ok(all
            .into_iter()
            .filter(|(m, _)| self.is_member(*m))
            .collect())
    }

    /// The names of members that a peer lacks, or has older ones of.
    pub fn names_missing_from(&self, have: &BTreeMap<MemberId, u64>) -> Result<Vec<Item>, Error> {
        let mut items = Vec::new();
        for (member, since) in self.name_dates()? {
            if have.get(&member).is_some_and(|theirs| *theirs >= since) {
                continue;
            }
            let find = "SELECT record FROM signed_names WHERE member = ?1";
            let record: Vec<u8> = self.db.query_row(find, [member.0], |r| r.get(0))?;
            let record = postcard::from_bytes(&record).map_err(|_| Error::Damaged)?;
            items.push(Item::Name(record));
        }
        Ok(items)
    }

    /// What everyone who is or was in the group wants to be called, as far as we know.
    pub fn chosen_names(&self) -> Result<BTreeMap<MemberId, String>, Error> {
        let mut find = self
            .db
            .prepare_cached("SELECT member, name FROM signed_names")?;
        let names = find.query_map([], |r| Ok((MemberId(r.get(0)?), r.get(1)?)))?;
        Ok(names.collect::<Result<_, _>>()?)
    }

    pub fn is_verified(&self, member: MemberId) -> Result<bool, Error> {
        let found = self
            .db
            .query_row(
                "SELECT verified FROM contacts WHERE member = ?1",
                [member.0],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.unwrap_or(false))
    }

    // Passing items between members

    /// True once after something that peers should compare lists for again: steps we ignored may
    /// have started to count, there may be room for posts we refused, or we read a post late and
    /// its author does not know.
    pub fn take_ask_again(&mut self) -> bool {
        let steps = self.log.as_mut().is_some_and(Log::take_ask_again);
        std::mem::take(&mut self.compare_again) || steps
    }

    fn steps_without_half(&self) -> Result<Vec<HeaderId>, Error> {
        let mut find = self
            .db
            .prepare_cached("SELECT id FROM steps WHERE payload IS NULL AND seq != 1")?;
        let ids = find.query_map([], |r| r.get(0).map(HeaderId))?;
        Ok(ids.collect::<Result<_, _>>()?)
    }

    /// Steps we hold, as far as we have any use for them.
    pub fn step_ids(&self) -> Result<BTreeSet<HeaderId>, Error> {
        let ids: Vec<[u8; 32]> = self
            .db
            .prepare(
                "SELECT id FROM steps WHERE payload IS NOT NULL OR seq = 1
                 UNION ALL SELECT id FROM later_steps WHERE payload IS NOT NULL",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut ids: BTreeSet<_> = ids.into_iter().map(HeaderId).collect();
        if let Some(log) = &self.log {
            let without = self.steps_without_half()?.into_iter();
            ids.extend(without.filter(|id| !log.wants_half(*id)));
        }
        Ok(ids)
    }

    /// The steps not to send us: those we hold, and those we chose not to keep. Limited to those this
    /// peer may know about.
    pub fn step_ids_for(&self, peer: MemberId) -> Result<BTreeSet<HeaderId>, Error> {
        let mut ids = self.step_ids()?;
        ids.extend(self.log.iter().flat_map(Log::ignored));
        if !self.is_member(peer) {
            ids.retain(|id| self.may_see_step(peer, *id));
        }
        Ok(ids)
    }

    /// The posts to tell a peer we have, including expired ones, so it does not send them again.
    ///
    /// Leaves out old ones, or the list would grow for as long as the community lasts. We still
    /// recognise those if they arrive.
    pub fn post_ids(&self) -> Result<BTreeSet<PostId>, Error> {
        let since = self.now().saturating_sub(LIST_SECONDS) as i64;
        let ids: Vec<[u8; 32]> = self
            .db
            .prepare("SELECT id FROM posts WHERE received >= ?1 ORDER BY received DESC LIMIT ?2")?
            .query_map(params![since, MAX_LISTED as i64], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(ids.into_iter().map(PostId).collect())
    }

    /// Whether we take messages from a peer. Stops removed members filling our disk.
    pub fn may_post(&self, peer: MemberId) -> bool {
        if self.has_left() || self.is_leaving(peer) && !self.comes_back(peer) {
            return false;
        }
        self.is_member(peer) || self.will_be_back().contains(&peer) || self.changed_their_mind(peer)
    }

    /// Whether a peer may receive an item. For anyone who is not a member now, see
    /// `Log::visible_to`.
    pub fn may_send(&self, peer: MemberId, item: &Item) -> bool {
        let of_the_group = matches!(item, Item::Step { .. } | Item::Leave(_));
        if self.has_left() && !of_the_group {
            return false;
        }
        if self.is_member(peer) {
            return of_the_group || !self.is_leaving(peer);
        }
        if matches!(item, Item::Leave(_)) {
            return self.hears_of_leaving(peer);
        }
        let Item::Step { signed, .. } = item else {
            return false;
        };
        SignedHeader::decode(signed).is_some_and(|s| self.may_see_step(peer, s.header.id()))
    }

    fn may_see_step(&self, peer: MemberId, step: HeaderId) -> bool {
        let Some(log) = &self.log else { return false };
        // Asked for every step in turn, and working it out reads the whole log.
        let version = (log.size(), log.tip());
        let mut visible = self.visible.borrow_mut();
        if visible.0 != Some(version) {
            *visible = (Some(version), BTreeMap::new());
        }
        let theirs = visible.1.entry(peer);
        theirs
            .or_insert_with(|| log.visible_to(peer, self.will_be_back().contains(&peer)))
            .contains(&step)
    }

    /// The steps we have that a peer lacks, oldest first.
    pub fn missing_steps(&self, have: &BTreeSet<HeaderId>) -> Result<Vec<HeaderId>, Error> {
        let ids: Vec<[u8; 32]> = self
            .db
            .prepare(
                "SELECT id FROM (SELECT 0 AS later, seq, id FROM steps
                 UNION ALL SELECT 1, seq, id FROM later_steps) ORDER BY later, seq",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let ids = ids.into_iter().map(HeaderId);
        Ok(ids.filter(|id| !have.contains(id)).collect())
    }

    /// The same, without those this peer may not have.
    pub fn missing_steps_for(
        &self,
        peer: MemberId,
        have: &BTreeSet<HeaderId>,
    ) -> Result<Vec<HeaderId>, Error> {
        let mut ids = self.missing_steps(have)?;
        if !self.is_member(peer) {
            ids.retain(|id| self.may_see_step(peer, *id));
        }
        Ok(ids)
    }

    pub fn step(&self, id: HeaderId) -> Result<Option<Item>, Error> {
        self.save_mark()?;
        Ok(self
            .db
            .prepare_cached(
                "SELECT signed, payload FROM steps WHERE id = ?1
                 UNION ALL SELECT signed, payload FROM later_steps WHERE id = ?1",
            )?
            .query_row([id.0], |r| {
                Ok(Item::Step {
                    signed: r.get(0)?,
                    payload: r.get(1)?,
                })
            })
            .optional()?)
    }

    pub fn steps_missing_from(&self, have: &BTreeSet<HeaderId>) -> Result<Vec<Item>, Error> {
        let ids = self.missing_steps(have)?;
        ids.into_iter()
            .filter_map(|id| self.step(id).transpose())
            .collect()
    }

    /// The posts we carry that a peer lacks, oldest first.
    pub fn missing_posts(&self, have: &BTreeSet<PostId>) -> Result<Vec<PostId>, Error> {
        // Left to choose, SQLite may read the whole table to avoid sorting.
        let ids: Vec<[u8; 32]> = self
            .db
            .prepare(
                "SELECT id FROM posts INDEXED BY posts_carried WHERE body IS NOT NULL ORDER BY seq",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let ids = ids.into_iter().map(PostId);
        Ok(ids.filter(|id| !have.contains(id)).collect())
    }

    /// The steps up to our position.
    fn reach(&self) -> BTreeSet<HeaderId> {
        match (&self.log, self.position) {
            (Some(log), Some(position)) => log.ancestors(position).collect(),
            _ => BTreeSet::new(),
        }
    }

    /// Our own posts that nobody has confirmed. A peer who already has one may have read it since,
    /// and confirms it if we send it again.
    pub fn unconfirmed_posts(&self) -> Result<Vec<PostId>, Error> {
        let reach = self.reach();
        let mut copies = self.waiting_copies()?;
        copies.retain(|(_, _, step)| reach.contains(step));
        Ok(copies.into_iter().map(|(_, post, _)| post).collect())
    }

    /// The copies we carry of our own unconfirmed messages: message ID, post and step.
    fn waiting_copies(&self) -> Result<Vec<([u8; 16], PostId, HeaderId)>, Error> {
        // Starts from what we still carry, not from what is waiting. A message that nobody ever
        // confirmed waits for good, so there are more of those each year. A message starts with
        // its version and kind, then its ID.
        let copies = self
            .db
            .prepare(
                "SELECT messages.id, sent.post, sent.step
                 FROM posts CROSS JOIN sent ON sent.post = posts.id
                 CROSS JOIN messages ON messages.author = ?1
                     AND messages.id = substr(message, iif(substr(message, 2, 1) = x'00', 3, 4), 16)
                     AND held = 0
                 WHERE posts.author = ?1 AND body IS NOT NULL
                 AND (substr(message, 1, 2) = x'0100' OR substr(message, 1, 3) = x'010601')
                 AND received >= (SELECT min(received) FROM posts WHERE body IS NOT NULL)
                 ORDER BY posts.seq",
            )?
            .query_map([self.me().0], |r| {
                Ok((r.get(0)?, PostId(r.get(1)?), HeaderId(r.get(2)?)))
            })?
            .collect::<Result<_, _>>()?;
        Ok(copies)
    }

    /// Nothing if we no longer carry it.
    pub fn carried(&self, id: PostId) -> Result<Option<Item>, Error> {
        self.save_mark()?;
        Ok(self
            .db
            .prepare_cached("SELECT step, body FROM posts WHERE id = ?1 AND body IS NOT NULL")?
            .query_row([id.0], |r| {
                Ok(Item::Post {
                    step: HeaderId(r.get(0)?),
                    body: r.get(1)?,
                })
            })
            .optional()?)
    }

    pub fn rejoin_requests(&self) -> Vec<Item> {
        self.rejoins.values().map(Asked::item).collect()
    }

    pub fn posts_missing_from(&self, have: &BTreeSet<PostId>) -> Result<Vec<Item>, Error> {
        let ids = self.missing_posts(have)?;
        let mut items = ids
            .into_iter()
            .filter_map(|id| self.carried(id).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        items.extend(self.rejoin_requests());
        Ok(items)
    }

    /// Takes in an item from anyone. New ones are queued to pass on. Returns a post's ID if we
    /// have read it, whether now or earlier.
    pub fn receive(&mut self, item: Item) -> Result<Option<PostId>, Error> {
        let before = self.db.total_changes();
        let result = self.together(|engine| engine.take_in(item));
        match &result {
            Err(e) if e.is_storage() => self.cannot_keep = true,
            // Something we had already says nothing about the disk.
            Ok(_) if self.db.total_changes() != before => self.cannot_keep = false,
            _ => {}
        }
        result
    }

    fn take_in(&mut self, item: Item) -> Result<Option<PostId>, Error> {
        // They deleted the chat and then changed their mind. What they had must not come back, and its keys
        // are used. Once they are let in, they start afresh.
        if let Item::Post { step, .. } = &item
            && self.leaving.coming_back
            && self.had_deleted()?
        {
            // It may be from after that, and the step that lets them in still on its way.
            return match self.is_for_us(*step)? {
                None if !self.log.as_ref().is_some_and(|l| l.has_later(*step)) => {
                    Err(Error::OutOfOrder)
                }
                _ => Ok(None),
            };
        }
        match item {
            // We only go on listening until we hear that we are out.
            Item::Post { .. }
            | Item::Rejoin(_)
            | Item::Move(..)
            | Item::Name(_)
            | Item::Picture(_)
                if self.has_left() =>
            {
                Ok(None)
            }
            Item::Leave(signed) => self.receive_leave(signed).map(|()| None),
            Item::Step { signed, payload } => {
                if self.receive_step(signed, payload)? {
                    self.settle()?;
                }
                Ok(None)
            }
            Item::Post { step, body } => {
                // Asking for the step would not help, since we would ignore it again.
                if self.log.as_ref().is_some_and(|l| l.is_ignored(step)) {
                    return Ok(None);
                }
                let id = post_id(step, &body);
                match self.receive_post(id, step, body) {
                    Ok(true) => self.settle()?,
                    Ok(false) => {}
                    Err(e) => return Err(e),
                }
                // Otherwise its author must not think that we have it. That includes something that
                // only a newer version understands.
                let read: bool = self.db.query_row(
                    "SELECT EXISTS (SELECT 1 FROM posts WHERE id = ?1 AND state = ?2
                     AND newer IS NULL)",
                    params![id.0, READ],
                    |r| r.get(0),
                )?;
                Ok(read.then_some(id))
            }
            Item::Rejoin(rejoin) => {
                self.receive_rejoin(Asked {
                    rejoin,
                    moved: None,
                });
                Ok(None)
            }
            Item::Move(rejoin, moved) => {
                self.receive_rejoin(Asked {
                    rejoin,
                    moved: Some(moved),
                });
                Ok(None)
            }
            Item::Address(signed) => self.receive_address(signed).map(|()| None),
            Item::Name(signed) => self.receive_name(signed).map(|()| None),
            Item::Picture(signed) => self.receive_picture(signed).map(|()| None),
        }
    }

    fn receive_rejoin(&mut self, asked: Asked) {
        if self.rejoin_is_useful(&asked) {
            self.outbox.push(asked.item());
            self.rejoins.insert(asked.member(), asked);
        }
    }

    fn receive_step(&mut self, bytes: Vec<u8>, payload: Option<Vec<u8>>) -> Result<bool, Error> {
        let signed = match read_step(self.log.as_ref(), &bytes).ok_or(Error::BadItem)? {
            Step::Known(signed) => signed,
            Step::Later(later) => return self.receive_later(&later, bytes, payload),
            Step::Wrong(wrong) => {
                let log = self.log.as_mut().ok_or(Error::BadItem)?;
                return match log.refuse(&wrong, &self.check) {
                    InsertError::Ignored => Ok(false),
                    e => Err(e.into()),
                };
            }
        };
        let id = signed.header.id();
        let mut payload = payload;
        let could_follow = self.cannot_follow().is_none();
        if let Some(p) = &payload {
            Payload::decode(p)?;
            if signed.header.commit != Payload::hash(p) {
                return Err(Error::BadItem);
            }
        }
        if self.log.as_ref().is_some_and(|l| l.get(id).is_some()) {
            let Some(p) = &payload else { return Ok(false) };
            if !self.log.as_ref().is_some_and(|l| l.wants_half(id)) {
                return Ok(false);
            }
            let filled = self.db.execute(
                "UPDATE steps SET payload = ?2 WHERE id = ?1 AND payload IS NULL",
                params![id.0, p],
            )?;
            if filled == 0 {
                return Ok(false);
            }
        } else {
            match &mut self.log {
                Some(log) => match log.insert(signed, &self.check) {
                    Ok(_) => {}
                    Err(InsertError::Ignored) => return Ok(false),
                    Err(InsertError::MissingParent(_)) => return Err(Error::OutOfOrder),
                    Err(e) => return Err(e.into()),
                },
                None => {
                    // The invite named the community, so nothing else can start our log.
                    if self.community() != Some(id) {
                        return Err(Error::OutOfOrder);
                    }
                    self.log = Some(Log::new(signed, &self.check)?);
                }
            }
            if !self.log.as_ref().is_some_and(|l| l.wants_half(id)) {
                payload = None;
            }
            save_step(&self.db, id, &bytes, payload.as_deref())?;
            self.keep_departures(id)?;
            self.events.push(Event::MembersChanged);
            // Someone senior may have built on a step whose other half we had no use for.
            let winning = self.log.as_ref().map(|l| l.winning_path());
            let without = self.steps_without_half()?;
            self.compare_again |= without
                .iter()
                .any(|id| winning.is_some_and(|w| w.contains(id)));
            // What we could not read may only count now.
            if could_follow {
                self.events
                    .extend(self.cannot_follow().map(Event::CannotFollow));
            }
        }
        self.outbox.push(Item::Step {
            signed: bytes,
            payload,
        });
        Ok(true)
    }

    /// Keeps a step that we cannot follow, and passes it on. It is read after an update. Never
    /// means that anything can move on, so it returns false.
    fn receive_later(
        &mut self,
        step: &Later,
        bytes: Vec<u8>,
        payload: Option<Vec<u8>>,
    ) -> Result<bool, Error> {
        if let Some(p) = &payload {
            if p.len() > MAX_PAYLOAD {
                return Err(Error::TooLarge);
            }
            if step.commit != Payload::hash(p) {
                return Err(Error::BadItem);
            }
        }
        if self.log.is_none() && self.community() == Some(step.id) {
            self.newer_group = true;
            return Err(Error::NeedsUpdate);
        }
        let could_follow = self.cannot_follow().is_none();
        let log = self.log.as_mut().ok_or(Error::OutOfOrder)?;
        let payload_size = payload.as_ref().map_or(0, Vec::len);
        if log.has_later(step.id) {
            let lacks =
                "SELECT EXISTS (SELECT 1 FROM later_steps WHERE id = ?1 AND payload IS NULL)";
            let lacks: bool = self.db.query_row(lacks, [step.id.0], |r| r.get(0))?;
            if payload.is_none() || !lacks || !log.grow_later(step.id, payload_size) {
                return Ok(false);
            }
            self.db.execute(
                "UPDATE later_steps SET payload = ?2 WHERE id = ?1",
                params![step.id.0, payload],
            )?;
        } else {
            match log.keep_later(step, bytes.len() + payload_size, &self.check) {
                Ok(()) => {}
                Err(InsertError::Ignored) => return Ok(false),
                Err(InsertError::MissingParent(_)) => return Err(Error::OutOfOrder),
                Err(e) => return Err(e.into()),
            }
            self.db.execute(
                "INSERT INTO later_steps (id, signed, payload) VALUES (?1, ?2, ?3)",
                params![step.id.0, bytes, payload],
            )?;
        }
        if could_follow {
            self.events
                .extend(self.cannot_follow().map(Event::CannotFollow));
        }
        self.outbox.push(Item::Step {
            signed: bytes,
            payload,
        });
        Ok(false)
    }

    /// Goes on with the steps that an older version of this app kept without understanding them.
    fn read_later(&mut self) -> Result<(), Error> {
        let kept: Vec<i64> = self
            .db
            .prepare("SELECT seq FROM later_steps ORDER BY seq")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for seq in kept {
            let Some(log) = &mut self.log else {
                return Ok(());
            };
            // One at a time, since together they may be large.
            let (signed, payload): (Vec<u8>, Option<Vec<u8>>) = self.db.query_row(
                "SELECT signed, payload FROM later_steps WHERE seq = ?1",
                [seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let size = signed.len() + payload.as_ref().map_or(0, Vec::len);
            let step = read_step(Some(log), &signed);
            if let Some(Step::Later(later)) = &step
                && log.restore_later(later, size).is_ok()
            {
                continue;
            }
            self.db
                .execute("DELETE FROM later_steps WHERE seq = ?1", [seq])?;
            // If it turns out to be wrong, it is as if it had only come now. An admin with an
            // altered app may have made it so, and that must not keep anyone out of their profile.
            if step.is_some() {
                match self.receive_step(signed, payload) {
                    Err(e) if e.is_storage() => return Err(e),
                    _ => {}
                }
            }
        }
        let steps: Vec<[u8; 32]> = self
            .db
            .prepare("SELECT DISTINCT step FROM posts WHERE state = ?1")?
            .query_map([AFTER_LATER], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for step in steps {
            let Some(ours) = self.is_for_us(HeaderId(step))? else {
                continue;
            };
            self.db.execute(
                "UPDATE posts SET state = ?1 WHERE state = ?2 AND step = ?3",
                params![if ours { PENDING } else { NOT_OURS }, AFTER_LATER, step],
            )?;
        }
        Ok(())
    }

    fn receive_post(&mut self, id: PostId, step: HeaderId, body: Vec<u8>) -> Result<bool, Error> {
        if body.len() > MAX_BODY {
            return Err(Error::TooLarge);
        }
        let log = self.log.as_ref().ok_or(Error::OutOfOrder)?;
        let state = match self.is_for_us(step)? {
            Some(true) => PENDING,
            Some(false) => NOT_OURS,
            None if log.has_later(step) => AFTER_LATER,
            None => return Err(Error::OutOfOrder),
        };
        // Every member passes on every post, so most arrivals are repeats. Do not write for those.
        let known: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE id = ?1)",
            [id.0],
            |r| r.get(0),
        )?;
        if known {
            return Ok(false);
        }
        self.db.execute(
            "INSERT INTO posts (id, step, body, received, state) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id.0, step.0, body, self.date()? as i64, state],
        )?;
        // Only reading it tells us whose share it counts towards. We confirm this one ourselves.
        let compare_again = self.compare_again;
        self.read_posts()?;
        self.compare_again = compare_again;
        if !self.has_room_for(id)? {
            return Err(Error::Full);
        }
        self.outbox.push(Item::Post { step, body });
        Ok(true)
    }

    /// Forgets a post that nobody we know wrote if there are too many of those. `read_post` has
    /// already done the same for one that somebody did write.
    fn has_room_for(&mut self, id: PostId) -> Result<bool, Error> {
        let state: Option<i64> = self
            .db
            .query_row("SELECT state FROM posts WHERE id = ?1", [id.0], |r| {
                r.get(0)
            })
            .optional()?;
        let since = self.date()?.saturating_sub(CARRY_SECONDS);
        match state {
            None => Ok(false),
            Some(READ) => Ok(true),
            Some(state) if count_unknown(&self.db, state != NOT_OURS, since)? > MAX_SHARE => {
                self.db.execute("DELETE FROM posts WHERE id = ?1", [id.0])?;
                // Those we could never read are only carried for others, who have it.
                if state != NOT_OURS {
                    self.refused.insert(None);
                }
                Ok(false)
            }
            Some(_) => Ok(true),
        }
    }

    // Catching up

    /// Moves to the latest step we can reach, reads what we can, and asks for what we cannot.
    fn settle(&mut self) -> Result<(), Error> {
        self.sort_by_channel()?;
        self.advance()?;
        self.note_channels()?;
        self.note_moves()?;
        self.read_posts()?;
        self.note_right_copy()?;
        if self.note_stopped() {
            return Ok(());
        }
        self.ask_to_stay()?;
        self.read_far()?;
        self.ask_for_missing()?;
        self.send_again()?;
        self.ask_to_rejoin()?;
        self.leave_again()?;
        self.note_removal()?;
        self.renew_address()
    }

    /// Whether we were in the group and are not any more, also if we have deleted what we had from it
    /// and only heard of it again. Someone who was only left out by a split is not removed.
    pub fn is_removed(&self) -> bool {
        self.log.is_some()
            && !self.is_member(self.me())
            && !self.will_be_added_back()
            && (self.was_let_in() || self.was_ever_member(self.me()) && !self.is_joining())
    }

    /// Whether they are using an invite now. They first hear what happened before it, such as that
    /// they were let in and removed earlier.
    pub fn is_joining(&self) -> bool {
        !self.is_current() && self.asked_to_join.is_some_and(|at| at.elapsed() < JOINING)
    }

    /// Notes since when we are out of the group, or that we are back.
    fn note_removal(&mut self) -> Result<(), Error> {
        if self.is_current() {
            self.asked_to_join = None;
        }
        let noted = meta_number(&self.db, REMOVED)?.is_some();
        if self.is_removed() && !noted {
            set_meta(&self.db, REMOVED, &self.date()?.to_le_bytes())?;
        } else if !self.is_removed() && noted {
            self.db
                .execute("DELETE FROM meta WHERE name = ?1", [REMOVED])?;
        }
        Ok(())
    }

    /// When everything from the group we were removed from may be deleted, in seconds since 1970. It
    /// happens once we have heard from the others since. See `delete_when_due`.
    pub fn deletes_at(&self) -> Result<Option<u64>, Error> {
        // Whoever left keeps the chat for as long as they like, or has deleted it already.
        if !self.is_removed() || self.has_left() {
            return Ok(None);
        }
        let since = meta_number(&self.db, REMOVED)?.unwrap_or(self.date()?);
        Ok(Some(since.saturating_add(KEEP_AFTER_REMOVAL)))
    }

    /// Deletes everything from the group we were removed from if it is time to, or from channels that
    /// were deleted. `heard` is whether someone who would know has told us lately what happened. If not, or if we
    /// cannot understand it, we may have been let back in, or a channel brought back, so it waits for
    /// longer. Not for ever, since it has to go some day.
    pub fn delete_when_due(&mut self, heard: bool) -> Result<(), Error> {
        self.stay_out()?;
        // The last of it, such as who was in the group.
        if self.leaving.keep == Some(false) && self.is_out()? {
            return match self.is_joining() || self.chose_lately()? {
                true => Ok(()),
                false => self.delete_group(),
            };
        }
        let Some(mut at) = self.deletes_at()? else {
            let mut keep = KEEP_DELETED;
            if !heard || self.cannot_follow().is_some() {
                keep += KEEP_IF_UNSURE;
            }
            return self.forget_channels(self.trusted()?.saturating_sub(keep));
        };
        if !heard || self.cannot_follow().is_some() {
            at = at.saturating_add(KEEP_IF_UNSURE);
        }
        if self.trusted()? < at || self.is_joining() {
            return Ok(());
        }
        self.delete_group()
    }

    /// Whether we are the owner, and the only one in the group. Then nobody loses anything if it goes.
    pub fn is_alone(&self) -> bool {
        let alone = |l: &Log| l.roster().members().len() == 1 && self.will_be_back().is_empty();
        self.is_current() && self.my_rank() == Rank::OWNER && self.log.as_ref().is_some_and(alone)
    }

    /// Whether our keys are wrong and nobody can give us others, since we are the owner and there is no
    /// admin. All that is left is to make another group.
    pub fn is_stuck(&self) -> bool {
        self.has_wrong_keys() && self.nobody_could_add_us_back()
    }

    /// Whether we are the owner and have the wrong keys. An admin's app may still help, but perhaps none
    /// will ever be there again. The app cannot know, and the owner cannot leave.
    pub fn may_start_over(&self) -> bool {
        self.has_wrong_keys() && self.my_rank() == Rank::OWNER
    }

    /// Deletes everything from a group that we were removed from or left, that only we are in, or that
    /// we may never be able to use again: its messages, members and keys. We stay the same person, so we can be invited back, and are free to
    /// join or make another group.
    pub fn delete_group(&mut self) -> Result<(), Error> {
        self.together(|engine| {
            // They may have been let back in while they were asked.
            let may_go = engine.is_alone() || engine.may_start_over();
            if !engine.is_removed() && !engine.has_left() && !may_go {
                return Err(Error::Behind);
            }
            let tx = Nested::begin(&engine.db)?;
            leaving::remember_deleted(&tx)?;
            tetherless_store::empty_all_but(&tx, &["meta", "deleted"])?;
            let names: Vec<String> = tx
                .prepare("SELECT name FROM meta")?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for name in names.iter().filter(|n| !NOT_GROUP.contains(&n.as_str())) {
                tx.execute("DELETE FROM meta WHERE name = ?1", [name])?;
            }
            // The keys that were wrong are gone. This never was an older copy.
            if engine.has_wrong_keys() {
                tx.execute("DELETE FROM meta WHERE name = ?1", [OLD_COPY])?;
            }
            // The next group gets another address, since everyone in this one knows the last.
            engine.endpoint_secret()?;
            Ok(tx.commit()?)
        })?;
        if self.has_wrong_keys() {
            self.old_copy = None;
        }
        self.wrong_keys = false;
        (self.log, self.group, self.position) = (None, None, None);
        (self.channels_noted, self.channels_sorted) = (None, None);
        *self.visible.borrow_mut() = Default::default();
        *self.missed.borrow_mut() = None;
        self.quiet.clear();
        self.broken.clear();
        self.rejoins.clear();
        self.adding_back.clear();
        self.found_far.clear();
        self.refused.clear();
        self.outbox.clear();
        self.timings = Timings::default();
        (self.announced, self.address_checked) = (None, None);
        self.go_back_at = None;
        self.moves.clear();
        self.renames.clear();
        self.new_pictures.clear();
        self.left_out_until = None;
        self.corrected = (0, 0);
        let new = tetherless_net::endpoint_id(&self.endpoint_secret()?);
        if let Some((endpoint, _)) = &mut self.address {
            *endpoint = new;
        }
        (self.answering, self.compare_again) = (false, false);
        self.asked_to_join = None;
        self.leaving = Leaving::default();
        (self.wrong_members, self.repairing) = (false, REPAIRING);
        self.events.push(Event::Deleted);
        Ok(())
    }

    /// Does what was put off to limit its cost. Call this every second or so.
    pub fn catch_up(&mut self) -> Result<(), Error> {
        self.stay_out()?;
        if self.wrong_members && self.old_copy.is_none() {
            self.check_our_keys()?;
        }
        let now = self.now();
        // A clock that went back must not make this wait longer.
        if let Some(until) = self.left_out_until
            && (now >= until || until - now > 60 * 60)
        {
            self.left_out_until = None;
            self.compare_again = true;
        }
        if self.newer_unread {
            // That was undone too if something could not be saved when this opened.
            self.check_our_keys()?;
            self.together(|e| {
                e.start_counting_new()?;
                e.note_given_up()?;
                e.read_later()?;
                e.read_newer()?;
                e.settle()
            })?;
            self.newer_unread = false;
        }
        if self.answering && self.is_current() {
            self.together(Self::answer_requests)?;
        }
        let waiting: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE state IN (?1, ?2, ?3, ?4))",
            params![PENDING, UNREADABLE, FAR, ASK_ONCE_MORE],
            |r| r.get(0),
        )?;
        let now = self.now();
        let ready = self.asking.ready(now) || self.looking_far.ready(now);
        if !waiting || !ready || !self.is_current() {
            return Ok(());
        }
        self.together(|engine| {
            engine.read_far()?;
            engine.ask_for_missing()
        })
    }

    fn payload(&self, id: HeaderId) -> Result<Option<Payload>, Error> {
        let bytes: Option<Vec<u8>> = self
            .db
            .query_row("SELECT payload FROM steps WHERE id = ?1", [id.0], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        Ok(bytes.map(|b| Payload::decode(&b)).transpose()?)
    }

    fn advance(&mut self) -> Result<(), Error> {
        let mut announce = false;
        while let Some(next) = self.next_move()? {
            let me = self.me();
            let log = self.log.as_ref().ok_or(Error::NotMember)?;
            let header = log.get(next).ok_or(Error::Damaged)?.header.clone();
            let roster = log.roster_at(next).ok_or(Error::Damaged)?.clone();
            let first = log
                .get(log.community())
                .ok_or(Error::Damaged)?
                .header
                .clone();
            let payload = self.payload(next)?.ok_or(Error::Damaged)?;
            let joins = header.adds(me);
            let added = header.changes.iter().any(|c| matches!(c, Change::Add(_)));
            // Being added back skips steps, which may have removed someone. It may also follow putting
            // back an old profile, which has invites that were used since.
            // Someone who is no longer an admin has invites that cannot work.
            let cancels = joins
                || roster.rank(me) == Rank::NONE
                || header.changes.iter().any(|c| c.taken_out().is_some());
            let back = brings_back(log, &header);
            let was_member = self.is_in_group();
            let listed = |id| matches!(log.roster_at(id), Some(r) if r.members().contains(&me));
            // So that what they deleted does not come back.
            let deleted = self.leaving.keep == Some(false)
                || meta(&self.db, COMING_BACK)?.is_some_and(|deleted| deleted == [1]);
            let starts_over = joins
                && (self.position.is_none() || deleted)
                && log.ancestors(next).skip(1).any(listed);
            // Someone who left and did not ask for this still wants to go. See `leave_again`.
            let returns = joins && self.comes_by_choice(&header)?;
            let (now, date, trusted) = (self.now(), self.date()?, self.trusted()?);
            let recent = self.trusted_date()?;

            // Reads first anything sent before this step, while its keys are still current.
            self.read_posts()?;
            let tx = Nested::begin(&self.db)?;
            let mls = mls(&tx)?;
            let result = match &mut self.group {
                Some(group) if !joins => group.apply(&mls, &header, &payload, &roster),
                _ => Group::join(&mls, &payload, &first, &roster).map(|g| self.group = Some(g)),
            };
            if matches!(result, Err(tetherless_crypto::Error::KeyAlreadyUsed)) {
                self.reused_keys.insert(next.0);
            }
            let saved = result.map_err(Error::from).and_then(|()| {
                if starts_over {
                    set_meta(&tx, STARTED_AT, &next.0)?;
                }
                if joins {
                    save_fresh_keys(&tx, self.old_copy)?;
                    if self.old_copy.is_some() {
                        set_meta(&tx, BACK_AT, &next.0)?;
                    }
                    set_meta(&tx, RESEND, &[])?;
                    if returns {
                        forget_parting(&tx)?;
                        tx.execute(
                            "DELETE FROM meta WHERE name IN (?1, ?2)",
                            [COMING_BACK, leaving::CHOSE],
                        )?;
                    }
                    // The new group has no past epochs.
                    tx.execute("DELETE FROM epochs", [])?;
                    // Whoever we asked before may have ignored the version we asked on.
                    tx.execute(
                        "UPDATE posts SET state = ?2 WHERE state = ?1 AND body IS NOT NULL",
                        params![REQUESTED, UNREADABLE],
                    )?;
                } else if roster.members().contains(&me) {
                    epoch_ended(&tx, date)?;
                    if back {
                        ask_whoever_is_back(&tx, recent)?;
                    }
                }
                if cancels {
                    cancel_invites(&tx, now)?;
                }
                let group = self.group.as_mut().ok_or(Error::Damaged)?;
                forget_old_keys(&tx, group, trusted)?;
                save_position(&tx, next, group)?;
                set_meta(
                    &tx,
                    "joined",
                    &if joins {
                        next.0.to_vec()
                    } else {
                        meta(&tx, "joined")?.unwrap_or_default()
                    },
                )?;
                Ok(())
            });
            drop(mls);
            let saved = saved.and_then(|()| Ok(tx.commit()?));
            if let Err(e) = saved {
                if e.is_storage() {
                    return Err(e);
                }
                self.broken.insert(next);
                self.reload()?;
                continue;
            }
            self.position = Some(next);
            // It was checked as well.
            self.wrong_members = false;
            if starts_over {
                self.sort_out_old_posts()?;
            }
            if joins {
                (self.old_copy, self.wrong_keys) = (None, false);
                if returns {
                    self.is_back();
                }
                self.events.push(Event::Joined);
            } else if was_member && !roster.members().contains(&me) {
                self.events.push(Event::Removed);
            }
            announce |= joins || added;
        }
        if announce && self.is_current() {
            self.announce()?;
        }
        Ok(())
    }

    fn is_in_group(&self) -> bool {
        let at = self.position.and_then(|p| self.log.as_ref()?.roster_at(p));
        self.group.is_some() && at.is_some_and(|r| r.members().contains(&self.me()))
    }

    /// The next step to apply, or the latest one that welcomes us in.
    fn next_move(&self) -> Result<Option<HeaderId>, Error> {
        let Some(log) = &self.log else {
            return Ok(None);
        };
        let path = log.winning_path();
        let at = self
            .position
            .and_then(|p| path.iter().position(|x| *x == p));
        let usable = |id: &HeaderId| -> Result<bool, Error> {
            Ok(!self.broken.contains(id) && self.payload(*id)?.is_some())
        };
        if let Some(next) = at.and_then(|i| path.get(i + 1))
            && self.is_in_group()
            && !log.adds(*next, self.me())
            && usable(next)?
        {
            return Ok(Some(*next));
        }
        let after = at.map_or(0, |i| i + 1);
        for id in path[after..].iter().rev() {
            if log.adds(*id, self.me()) && usable(id)? {
                return Ok(Some(*id));
            }
        }
        Ok(None)
    }

    fn read_posts(&mut self) -> Result<(), Error> {
        let (Some(log), Some(position)) = (&self.log, self.position) else {
            return Ok(());
        };
        if self.has_left() {
            return Ok(());
        }
        // On a losing version we still read what was sent on the way to our own position.
        let reach: BTreeSet<HeaderId> = log.ancestors(position).collect();
        // There can be thousands we cannot reach, so do not even look at those one by one.
        let steps: Vec<[u8; 32]> = self
            .db
            .prepare_cached("SELECT DISTINCT step FROM posts WHERE state = ?1")?
            .query_map([PENDING], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut pending: Vec<(i64, HeaderId)> = Vec::new();
        for step in steps.into_iter().filter(|s| reach.contains(&HeaderId(*s))) {
            let mut find = self
                .db
                .prepare_cached("SELECT seq FROM posts WHERE state = ?1 AND step = ?2")?;
            for seq in find.query_map(params![PENDING, step], |r| r.get(0))? {
                pending.push((seq?, HeaderId(step)));
            }
        }
        pending.sort_unstable_by_key(|(seq, _)| *seq);
        for (seq, step) in pending {
            let body: Option<Vec<u8>> = self
                .db
                .prepare_cached("SELECT body FROM posts WHERE seq = ?1")?
                .query_row([seq], |r| r.get(0))?;
            if let Some(body) = body {
                self.read_post(seq, step, &body, false)?;
            }
        }
        Ok(())
    }

    /// Tries a post whose author is far ahead of what we have read. That happens after missing
    /// thousands of their messages. It is slow, and the post may be fake, so repeats have to wait.
    fn read_far(&mut self) -> Result<(), Error> {
        while self.looking_far.ready(self.now()) {
            // A random one, so fake posts cannot always come first.
            let found: Option<(i64, [u8; 32], Vec<u8>)> = self
                .db
                .query_row(
                    "SELECT seq, step, body FROM posts WHERE state = ?1 AND body IS NOT NULL
                     ORDER BY random() LIMIT 1",
                    [FAR],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((seq, step, body)) = found else {
                return Ok(());
            };
            self.looking_far.used(self.now());
            let Some(author) = self.read_post(seq, HeaderId(step), &body, true)? else {
                continue;
            };
            // Finding someone for the first time is not junk, so the next person need not wait.
            if self.found_far.insert(author) {
                self.looking_far = LOOKING_FAR;
            }
            // Their other posts are close enough now.
            self.db.execute(
                "UPDATE posts SET state = ?2 WHERE state = ?1",
                params![FAR, PENDING],
            )?;
            self.read_posts()?;
        }
        Ok(())
    }

    /// Returns the author if it could be read.
    fn read_post(
        &mut self,
        seq: i64,
        step: HeaderId,
        body: &[u8],
        far: bool,
    ) -> Result<Option<MemberId>, Error> {
        let now = self.date()?;
        let since = now.saturating_sub(CARRY_SECONDS);
        let (Some(log), Some(group)) = (&self.log, &mut self.group) else {
            return Ok(None);
        };
        let roster = log.roster_at(step).ok_or(Error::Damaged)?;
        let tx = Nested::begin(&self.db)?;
        let opened = match far {
            true => group.decrypt_far(&mls(&tx)?, step, roster, body),
            false => group.decrypt(&mls(&tx)?, step, roster, body),
        };
        if matches!(opened, Err(tetherless_crypto::Error::KeyAlreadyUsed)) {
            self.reused_keys.insert(post_id(step, body).0);
        }
        if matches!(opened, Err(tetherless_crypto::Error::Storage)) {
            return Err(tetherless_crypto::Error::Storage.into());
        }
        let too_far = matches!(opened, Err(tetherless_crypto::Error::TooFarAhead));
        let state = if too_far && !far { FAR } else { UNREADABLE };
        let Ok((author, plain)) = opened else {
            drop(tx);
            self.db.execute(
                "UPDATE posts SET state = ?2 WHERE seq = ?1",
                params![seq, state],
            )?;
            self.reload()?;
            return Ok(None);
        };
        if count_from(&tx, author, since)? >= MAX_SHARE {
            // Undoes reading it too, so it can arrive again when there is room.
            drop(tx);
            self.db.execute("DELETE FROM posts WHERE seq = ?1", [seq])?;
            self.reload()?;
            self.refused.insert(Some(author));
            return Ok(None);
        }
        tx.execute(
            "UPDATE posts SET state = ?2, author = ?3 WHERE seq = ?1",
            params![seq, READ, author.0],
        )?;
        match unpack(&plain) {
            Ok(content) => {
                let new = act_on(&tx, self.me.id(), author, content, now)?;
                self.events.extend(new.map(Event::Message));
            }
            Err(Unusable::Newer) => {
                let first: bool = tx.query_row(
                    "SELECT NOT EXISTS (SELECT 1 FROM posts
                     WHERE author = ?1 AND newer IS NOT NULL)",
                    [author.0],
                    |r| r.get(0),
                )?;
                let kept: i64 = tx.query_row(
                    "SELECT coalesce(sum(length(newer)), 0) FROM posts
                     WHERE author = ?1 AND newer IS NOT NULL",
                    [author.0],
                    |r| r.get(0),
                )?;
                // Its key is gone once it has been decrypted, so this is the only way to read it
                // later. With no room, only the fact that it came is kept.
                let room = kept as usize + plain.len() <= MAX_NEWER;
                let keep = if room { plain.as_slice() } else { &[] };
                tx.execute(
                    "UPDATE posts SET newer = ?2 WHERE seq = ?1",
                    params![seq, keep],
                )?;
                if let Some(message) = label(&plain) {
                    let new = show(&tx, self.me.id(), author, message, now)?;
                    self.events.extend(new.map(Event::Message));
                }
                self.events
                    .extend(first.then_some(Event::NeedsUpdate(author)));
            }
            Err(Unusable::Invalid) => {}
        }
        tx.commit()?;
        self.compare_again = true;
        Ok(Some(author))
    }

    /// Sends our own messages again to members who should have been able to read them.
    fn send_again(&mut self) -> Result<(), Error> {
        if !self.is_current() {
            return Ok(());
        }
        self.answer_requests()?;
        let Some(resend) = meta(&self.db, RESEND)? else {
            return Ok(());
        };
        // Once is enough, since nobody's confirmation from there counts any more.
        if resend.is_empty() {
            self.forget_losing_confirmations()?;
            set_meta(&self.db, RESEND, &[1])?;
        }
        if self.resend_from_losing_side()? {
            self.db
                .execute("DELETE FROM meta WHERE name = ?1", [RESEND])?;
        }
        Ok(())
    }

    /// Sends what members asked for, up to `MAX_AGAIN` in a week. The rest waits until there is
    /// room, or for `catch_up` if there is more than we should do at once.
    fn answer_requests(&mut self) -> Result<(), Error> {
        self.answering = false;
        let waiting = "SELECT EXISTS (SELECT 1 FROM requests)";
        if !self.db.query_row(waiting, [], |r| r.get(0))? {
            return Ok(());
        }
        let since = self.date()?.saturating_sub(CARRY_SECONDS);
        let mut room = MAX_AGAIN.saturating_sub(count_from(&self.db, self.me(), since)?);
        if room == 0 {
            return Ok(());
        }
        let requests = self.next_requests()?;
        let mut announce = false;
        for request in requests {
            if room == 0 {
                break;
            }
            let (to, sent) = (request.to, self.outbox.len());
            self.answer_request(request, &mut announce)?;
            self.last_answered = to;
            room -= (self.outbox.len() - sent) as u64;
        }
        if announce {
            self.announce()?;
        }
        self.answering = room > 0 && self.db.query_row(waiting, [], |r| r.get(0))?;
        Ok(())
    }

    /// The next requests to answer, one from each member in turn. Otherwise someone who asks for
    /// thousands would keep everyone else waiting.
    fn next_requests(&self) -> Result<Vec<Request>, Error> {
        // Listing them this way skips over what each of them asked for.
        let mut find = self
            .db
            .prepare_cached("SELECT min(member) FROM requests WHERE member > ?1")?;
        let mut members: Vec<[u8; 32]> = Vec::new();
        let mut last: Vec<u8> = Vec::new();
        while let Some(member) = find.query_row([&last], |r| r.get::<_, Option<[u8; 32]>>(0))? {
            members.push(member);
            last = member.to_vec();
        }
        let next = members.partition_point(|m| *m <= self.last_answered.0);
        members.rotate_left(next);

        let each = (AGAIN_AT_ONCE / members.len().max(1)).max(1);
        let mut requests = Vec::new();
        for member in members {
            let rows = self
                .db
                .prepare_cached(
                    "SELECT requests.rowid, message, step, post, lacking
                     FROM requests JOIN sent USING (post)
                     WHERE member = ?1 ORDER BY requests.rowid LIMIT ?2",
                )?
                .query_map(params![member, each as i64], |r| {
                    Ok(Request {
                        row: r.get(0)?,
                        to: MemberId(member),
                        message: r.get(1)?,
                        step: HeaderId(r.get(2)?),
                        post: PostId(r.get(3)?),
                        lacking: r.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            requests.extend(rows.into_iter().enumerate());
        }
        requests.sort_by_key(|(turn, _)| *turn);
        Ok(requests.into_iter().map(|(_, request)| request).collect())
    }

    fn answer_request(&mut self, request: Request, announce: &mut bool) -> Result<(), Error> {
        let again = self.already_sent_again(&request)?;
        let Request {
            row,
            to,
            message,
            step,
            post,
            lacking,
        } = request;
        self.db
            .execute("DELETE FROM requests WHERE rowid = ?1", [row])?;
        let log = self.log.as_ref().ok_or(Error::NotMember)?;
        let entitled = log
            .roster_at(step)
            .is_some_and(|r| r.members().contains(&to));
        if !entitled || !self.is_member(to) {
            return Ok(());
        }
        let content = unpack(&message);
        let id = content.as_ref().ok().and_then(Content::text).map(|t| t.id);
        match content {
            _ if again => {}
            // An old address would replace the current one.
            Ok(Content::Presence { .. }) => *announce = true,
            // An old request would not say what has been answered since, so make a new one.
            Ok(Content::Missing(posts) | Content::MissingAgain { posts, .. }) => {
                let oldest = oldest_to_ask_for(self.now());
                for post in posts {
                    self.db.execute(
                        "UPDATE posts SET state = ?1 WHERE id = ?2 AND state = ?3
                         AND (received >= ?4
                         OR id IN (SELECT post FROM answered WHERE lacking = 1))",
                        params![ASK_ONCE_MORE, post.0, REQUESTED, oldest],
                    )?;
                }
            }
            // If so, `resend_from_losing_side` sends it once they are gone.
            _ if self.would_reach_someone_removed(step) => {}
            _ if id.is_some() && !lacking && self.someone_new_would_read(&message)? => {
                if !self.told_about_copies(post, to)? {
                    let all = copies_of(&self.db, &message)?;
                    self.post(&pack(&Content::Copies { post, all }), |_| Ok(()))?;
                }
            }
            _ => {
                self.post(&message, |_| Ok(()))?;
                if let Some(id) = id {
                    self.timings.sent_again(id);
                    // We may have said that it is no longer being sent.
                    self.events.push(Event::StatusChanged);
                }
            }
        }
        Ok(())
    }

    /// Whether another copy of a message could be read by someone who joined after all the others.
    fn someone_new_would_read(&self, message: &[u8]) -> Result<bool, Error> {
        let (Some(log), Some(position)) = (&self.log, self.position) else {
            return Err(Error::NotMember);
        };
        let steps: Vec<[u8; 32]> = self
            .db
            .prepare_cached(
                "SELECT DISTINCT step FROM sent
                 WHERE substr(message, 1, 18) = substr(?1, 1, 18) AND message = ?1",
            )?
            .query_map([message], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let rosters: Vec<_> = steps
            .into_iter()
            .filter_map(|step| log.roster_at(HeaderId(step)))
            .collect();
        let now = log.roster_at(position).ok_or(Error::Damaged)?;
        let mut members = now.members().iter();
        Ok(!members.all(|m| rosters.iter().any(|r| r.members().contains(m))))
    }

    /// Whether this person can still get a `Copies` that we sent about this post.
    fn told_about_copies(&self, post: PostId, to: MemberId) -> Result<bool, Error> {
        let (Some(log), Some(position)) = (&self.log, self.position) else {
            return Err(Error::NotMember);
        };
        // It starts with its kind and the post, and there is an index on that.
        let start = pack(&Content::Copies {
            post,
            all: Vec::new(),
        });
        let steps: Vec<[u8; 32]> = self
            .db
            .prepare_cached(
                "SELECT sent.step FROM sent JOIN posts ON id = sent.post
                 WHERE substr(message, 1, 18) = substr(?1, 1, 18) AND body IS NOT NULL",
            )?
            .query_map([start], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let readable = readable_steps(log, position, to);
        Ok(steps.into_iter().any(|s| readable.contains(&HeaderId(s))))
    }

    /// Whether a message was already sent again so that this person can read it. They may ask again
    /// anyway, since they cannot tell that a message answers their request. Another copy would
    /// cost everyone, and whoever joined in the meantime could read it.
    fn already_sent_again(&self, request: &Request) -> Result<bool, Error> {
        let Request {
            to, message, post, ..
        } = request;
        let (Some(log), Some(position)) = (&self.log, self.position) else {
            return Err(Error::NotMember);
        };
        // Newest first, and only until one settles it, since there can be thousands of the same
        // address. The first copy does not count, as it may be the one they could not read. The
        // start has the message's random ID, and there is an index on it.
        let mut find = self.db.prepare_cached(
            "SELECT step, post = ?2, EXISTS (
                 SELECT 1 FROM posts INDEXED BY posts_carried
                 WHERE id = post AND body IS NOT NULL
             ) FROM sent
             WHERE substr(message, 1, 18) = substr(?1, 1, 18) AND message = ?1
             AND rowid > (
                 SELECT rowid FROM sent
                 WHERE substr(message, 1, 18) = substr(?1, 1, 18) AND message = ?1
                 ORDER BY rowid LIMIT 1
             ) ORDER BY rowid DESC",
        )?;
        let mut copies = find.query(params![message, post.0])?;
        let mut readable = None;
        while let Some(copy) = copies.next()? {
            let (step, asked, carried): ([u8; 32], bool, bool) =
                (copy.get(0)?, copy.get(1)?, copy.get(2)?);
            // Once per epoch is enough, even if they ask for that very copy. But nobody can get
            // one that has expired.
            if carried && step == position.0 {
                return Ok(true);
            }
            // If they could not read this one, they could not read those before it either.
            if asked {
                break;
            }
            let readable = readable.get_or_insert_with(|| readable_steps(log, position, *to));
            if carried && readable.contains(&HeaderId(step)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whoever confirmed what we wrote on a version of the log that lost was on that side too. So it
    /// is still waiting, or was never delivered if it is too old to send again.
    fn forget_losing_confirmations(&mut self) -> Result<(), Error> {
        let ours = self.reach();
        let mut steps = self.db.prepare("SELECT DISTINCT step FROM sent")?;
        let steps: Vec<[u8; 32]> = steps
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut changed = 0;
        for step in steps.into_iter().filter(|s| !ours.contains(&HeaderId(*s))) {
            let messages: Vec<Vec<u8>> = self
                .db
                .prepare_cached("SELECT message FROM sent WHERE step = ?1")?
                .query_map([step], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for message in messages {
                let content = unpack(&message).ok();
                let Some(Text { id, .. }) = content.as_ref().and_then(Content::text) else {
                    continue;
                };
                let copies: Vec<[u8; 32]> = self
                    .db
                    .prepare_cached(
                        "SELECT step FROM sent
                         WHERE substr(message, 1, 18) = substr(?1, 1, 18) AND message = ?1",
                    )?
                    .query_map([&message], |r| r.get(0))?
                    .collect::<Result<_, _>>()?;
                if copies.iter().any(|s| ours.contains(&HeaderId(*s))) {
                    continue;
                }
                let lost = self.db.execute(
                    "UPDATE messages SET held = 0 WHERE author = ?1 AND id = ?2 AND held = 1",
                    params![self.me().0, id],
                )?;
                if lost > 0 {
                    self.wait_again(id)?;
                }
                changed += lost;
                self.timings.waiting_again(*id);
            }
        }
        if changed > 0 {
            self.events.push(Event::StatusChanged);
        }
        Ok(())
    }

    /// Sends again what we wrote on a version of the log that lost. Others may have ignored the
    /// steps it was written after, and then they never even store it, so they cannot ask.
    ///
    /// Returns whether everything could be sent.
    fn resend_from_losing_side(&mut self) -> Result<bool, Error> {
        let (Some(log), Some(position)) = (&self.log, self.position) else {
            return Ok(false);
        };
        let shared: BTreeSet<HeaderId> = log.ancestors(position).collect();
        let oldest = self.trusted_date()?.saturating_sub(CARRY_SECONDS) as i64;
        let rows: Vec<(Vec<u8>, [u8; 32])> = self
            .db
            .prepare(
                "SELECT message, sent.step FROM sent JOIN posts ON posts.id = sent.post
                 WHERE received >= ?1 ORDER BY seq",
            )?
            .query_map([oldest], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut done: BTreeSet<Vec<u8>> = rows
            .iter()
            .filter(|(_, step)| shared.contains(&HeaderId(*step)))
            .map(|(message, _)| message.clone())
            .collect();
        let mut all = true;
        for (message, step) in rows {
            let is_text = TEXT_STARTS.iter().any(|start| message.starts_with(start));
            if !is_text || !done.insert(message.clone()) {
                continue;
            }
            if self.would_reach_someone_removed(HeaderId(step)) {
                all = false;
            } else {
                self.post(&message, |_| Ok(()))?;
            }
        }
        Ok(all)
    }

    /// Whether the group still has someone who had been removed when we wrote at this step. That
    /// happens if the version of the log with the removal lost.
    fn would_reach_someone_removed(&self, step: HeaderId) -> bool {
        let (Some(log), Some(position)) = (&self.log, self.position) else {
            return true;
        };
        let members = |at| log.roster_at(at).map(Roster::members);
        let ours: BTreeSet<HeaderId> = log.ancestors(step).collect();
        // Anyone removed since and invited back counts as new, and new members may read it.
        let mut stayed = members(position).cloned().unwrap_or_default();
        for at in log.ancestors(position) {
            stayed.retain(|m| members(at).is_some_and(|there| there.contains(m)));
            if ours.contains(&at) {
                break;
            }
        }
        !stayed
            .iter()
            .all(|m| members(step).is_some_and(|there| there.contains(m)))
    }

    /// Repeated requests come after new ones and in a random order, so junk that is repeated again
    /// and again cannot keep a real message out.
    fn ask_for_missing(&mut self) -> Result<(), Error> {
        // Until then they can wait, and are asked for together.
        let now = self.now();
        if !self.is_current() || !self.asking.ready(now) {
            return Ok(());
        }
        let ids: Vec<[u8; 32]> = self
            .db
            .prepare(
                "SELECT id FROM posts WHERE state IN (?1, ?2, ?3)
                 ORDER BY state = ?3, iif(state = ?3, random(), seq) LIMIT ?4",
            )?
            .query_map(
                params![PENDING, UNREADABLE, ASK_ONCE_MORE, MAX_MISSING as i64],
                |r| r.get(0),
            )?
            .collect::<Result<_, _>>()?;
        if ids.is_empty() {
            return Ok(());
        }
        let (mut posts, mut answered, mut lacking) = (Vec::new(), Vec::new(), Vec::new());
        for (at, id) in ids.into_iter().enumerate() {
            let who: Vec<(MemberId, bool)> = self
                .db
                .prepare_cached("SELECT author, lacking FROM answered WHERE post = ?1 LIMIT ?2")?
                .query_map(params![id, MAX_COPIES as i64], |r| {
                    Ok((MemberId(r.get(0)?), r.get(1)?))
                })?
                .collect::<Result<_, _>>()?;
            // The rest can go in the next request.
            if answered.len() + lacking.len() + who.len() > MAX_ANSWERED {
                break;
            }
            for (who, lacks) in who {
                let list = if lacks { &mut lacking } else { &mut answered };
                list.push((at as u16, who));
            }
            posts.push(PostId(id));
            self.db.execute(
                "UPDATE posts SET state = ?2 WHERE id = ?1",
                params![id, REQUESTED],
            )?;
        }
        self.asking.used(now);
        let content = match answered.is_empty() && lacking.is_empty() {
            true => Content::Missing(posts),
            false => Content::MissingAgain {
                posts,
                answered,
                lacking,
            },
        };
        self.post(&pack(&content), |_| Ok(()))
    }

    // Repairing after a split

    /// True when we belong to the community but our keys are on another version of it, or we have none
    /// because we deleted them before a removal was undone.
    pub fn is_stranded(&self) -> Result<bool, Error> {
        let Some(log) = &self.log else {
            return Ok(false);
        };
        // Perhaps we were added back in a step that we cannot read.
        if self.has_left() || self.cannot_follow().is_some() {
            return Ok(false);
        }
        // Without keys, what let us in may still have to arrive. If it did and does not work, that is
        // because we deleted what it needs.
        let path = log.winning_path().iter().rev();
        let mut let_in = path.filter(|id| log.adds(**id, self.me()));
        let has_keys = self.group.is_some() || self.is_old_copy();
        let could_have = has_keys || let_in.next().is_some_and(|id| self.broken.contains(id));
        if self.is_current()
            || self.next_move()?.is_some()
            || !could_have
            || self.stopped().is_some()
        {
            return Ok(false);
        }
        Ok(self.is_member(self.me()) || self.will_be_added_back())
    }

    fn ask_to_rejoin(&mut self) -> Result<(), Error> {
        if !self.is_stranded()? {
            return Ok(());
        }
        let me = self.me();
        let moved = self.wants_to_move();
        // Another copy of us may have asked too, for itself.
        let asked = self.rejoins.get(&me).is_some_and(|r| {
            r.moved == moved && self.rejoin_still_applies(r) && !self.others_were_added_since(r)
        });
        if asked {
            return Ok(());
        }
        let Some(tip) = self.log.as_ref().map(Log::tip) else {
            return Ok(());
        };
        let tx = Nested::begin(&self.db)?;
        let package = key_package(&mls(&tx)?, &self.me)?;
        tx.commit()?;
        let rejoin = match moved {
            None => self.me.sign_rejoin(tip, package),
            Some(moved) => self.me.sign_move(tip, package, moved),
        }?;
        // Leaving makes it void, also after a restart.
        let mut keys = leaving::asked_with(&self.db)?;
        keys.insert(0, rejoin.request.keys);
        keys.truncate(Leave::MAX_LISTED);
        set_meta(&self.db, leaving::ASKED_WITH, &encode(&keys))?;
        let asked = Asked { rejoin, moved };
        self.outbox.push(asked.item());
        self.rejoins.insert(me, asked);
        Ok(())
    }

    /// A request counts only until the member is added again after the step it names.
    fn rejoin_still_applies(&self, request: &Asked) -> bool {
        let Some(log) = &self.log else { return false };
        let path = log.winning_path();
        let Some(index) = path.iter().position(|p| *p == request.tip()) else {
            return false;
        };
        let member = request.member();
        let answered = path[index + 1..].iter().any(|id| log.adds(*id, member));
        let next = log.roster().next_move(member);
        let in_turn = request.moved.is_none_or(|moved| moved.number == next);
        !answered
            && in_turn
            && (self.is_member(member)
                || self.will_be_back().contains(&member)
                || self.changed_their_mind(member))
    }

    /// One of them may have used a copy of our keys, which then no longer work for us.
    fn others_were_added_since(&self, request: &Asked) -> bool {
        let Some(log) = &self.log else { return false };
        let path = log.winning_path().iter().rev();
        path.take_while(|id| **id != request.tip())
            .filter_map(|id| log.get(*id))
            .flat_map(|step| &step.header.changes)
            .any(|change| change.added().is_some())
    }

    /// Whether `request` was made after `old`, going by the step each names. One copy of a profile may
    /// ask to move while another only wants to be added back. Then the move counts.
    fn is_newer(&self, request: &Asked, old: &Asked) -> bool {
        if request.moved.is_some() != old.moved.is_some() {
            return request.moved.is_some();
        }
        let path = self.log.as_ref().map_or(&[][..], Log::winning_path);
        let place = |r: &Asked| path.iter().position(|id| *id == r.tip());
        // Whoever goes on with the copy they have wants nothing to do with what another asked for.
        let stays = |r: &Asked| r.moved.is_some_and(|m| m.stays);
        (place(request), stays(request)) > (place(old), stays(old))
    }

    fn rejoin_is_useful(&self, request: &Asked) -> bool {
        let known = self.rejoins.get(&request.member()).is_some_and(|old| {
            let counts = self.rejoin_still_applies(old) && !self.is_void(old);
            old == request || counts && !self.is_newer(request, old)
        });
        !known
            && !self.is_void(request)
            && self.rejoin_still_applies(request)
            && self.check.check_rejoin(&request.rejoin, request.moved)
            && self.rejoin_is_usable(request).unwrap_or(false)
    }

    /// Whether the keys in a request are what they should be, and nobody else asked with the same
    /// ones first. Otherwise a copy could keep the person it was copied from out.
    fn rejoin_is_usable(&self, request: &Asked) -> Result<bool, Error> {
        if request.moved.is_some_and(|m| m.stays) {
            return Ok(request.rejoin.key_package.is_empty());
        }
        let (member, mls) = (request.member(), mls(&self.db)?);
        let asked = Newcomer::parse(&mls, &request.rejoin.key_package)?;
        let others = self.rejoins.iter().filter(|(id, _)| **id != member);
        let clashes = others
            .filter(|(_, other)| self.rejoin_still_applies(other))
            .filter_map(|(_, other)| Newcomer::parse(&mls, &other.rejoin.key_package).ok())
            .any(|other| asked.clashes_with(&other));
        Ok(asked.id == member && !clashes)
    }

    /// Repairs an admin could make now: re-adding stranded people and redoing lost changes.
    fn repairs(&self) -> Result<(Vec<Change>, Vec<Newcomer>), Error> {
        let (mut changes, mut newcomers) = (Vec::new(), Vec::new());
        let (Some(log), true) = (&self.log, self.is_current()) else {
            return Ok((changes, newcomers));
        };
        let (roster, rank) = (log.roster(), self.my_rank());
        if rank == Rank::NONE {
            return Ok((changes, newcomers));
        }
        let lost = log.carry_over();
        for id in lost
            .remove
            .iter()
            .filter(|id| roster.may_remove(rank, **id))
        {
            changes.push(Change::Remove(*id));
        }
        let departures = self.departures().into_iter();
        changes
            .extend(departures.filter(|c| !lost.remove.iter().any(|id| c.member() == Some(*id))));
        // By now, others may have made too many for all of them.
        let fits = |change: &&Change| {
            let again = Header::child(log.tip(), self.me(), vec![(*change).clone()], [0; 32]);
            roster.apply(&again).is_ok()
        };
        changes.extend(lost.channels.iter().filter(fits).cloned());
        for (id, request) in &self.rejoins {
            let wait = self.adding_back.get(id);
            let too_soon = wait.is_some_and(|w| !w.ready(self.now()));
            let stays = request.moved.is_some_and(|m| m.stays);
            if *id == self.me() && !stays
                || too_soon
                || lost.remove.contains(id)
                || !self.rejoin_still_applies(request)
                || self.is_void(request)
            {
                continue;
            }
            if stays {
                // It says nothing about whether they want to be in the group.
                let leaves = changes.iter().any(|c| c.taken_out() == Some(*id));
                if self.is_member(*id) && !leaves {
                    changes.push(request.change());
                }
                continue;
            }
            let Ok(newcomer) = Newcomer::parse(&mls(&self.db)?, &request.rejoin.key_package) else {
                continue;
            };
            if newcomer.id != *id {
                continue;
            }
            changes.push(if self.is_member(*id) {
                request.change()
            } else {
                Change::Add(*id)
            });
            newcomers.push(newcomer);
        }
        Ok((changes, newcomers))
    }

    pub fn needs_repair(&self) -> Result<bool, Error> {
        let waits = self.wrong_members && !self.repairing.ready(self.now());
        Ok(!waits && !self.repairs()?.0.is_empty())
    }

    /// Makes the repairs in one step, or a few if there are many. Admins should wait their turn by rank, so they rarely clash.
    pub fn repair(&mut self) -> Result<(), Error> {
        let (changes, newcomers) = self.repairs()?;
        let stay = changes.iter().filter(|c| c.added_back().is_none());
        let stay = stay.filter_map(|c| Some(c.request()?.0.member()));
        let stay: Vec<_> = stay.collect();
        let changes: Vec<_> = changes.into_iter().map(|change| (change, None)).collect();
        let mut result = Ok(());
        for part in changes.chunks(MAX_REPAIRS) {
            match self.commit_what_works(part, &newcomers) {
                Err(e) if e.is_storage() => return Err(e),
                part => result = both(result, part),
            }
        }
        // Whoever could not be added has to wait too, or we would try each second.
        let now = self.now();
        if !changes.is_empty() {
            self.note_members(&result);
        }
        match &result {
            Err(e) if e.is_wrong_members() => self.repairing.used(now),
            _ => self.repairing = REPAIRING,
        }
        for id in newcomers.iter().map(|n| n.id).chain(stay) {
            let wait = self.adding_back.entry(id);
            wait.or_insert(ADDING_BACK).used(now);
        }
        result
    }

    /// Deletes carried ciphertext and old keys after 7 days. Run at start and then hourly.
    pub fn expire(&mut self) -> Result<(), Error> {
        let now = self.now();
        let was_ahead = self.clock_was_ahead(now)?;
        if was_ahead {
            self.start_the_week_now(now)?;
        }
        let is_ahead = self.trusted()? < now;
        if was_ahead || is_ahead && self.has_settled(CLOCK_DAYS)? {
            self.trust(now)?;
        } else if !is_ahead {
            if now > meta_number(&self.db, LATEST)?.unwrap_or(0) {
                set_meta(&self.db, LATEST, &now.to_le_bytes())?;
            }
            if meta(&self.db, CLOCK_BACK)?.is_none() {
                self.forget_meta(&[CLOCK_WAIT, CLOCK_DENIED])?;
            }
        }
        if meta(&self.db, HEARD)?.is_none() {
            self.heard_someone()?;
        }
        self.note_removal()?;
        self.stop_looking_back()?;
        // Until the clock is believed, nothing gets any older.
        let now = self.trusted()?;
        let limit = now.saturating_sub(CARRY_SECONDS) as i64;
        // We can no longer look for these, so ask for them instead.
        self.db.execute(
            "UPDATE posts SET state = ?1 WHERE state = ?2 AND received < ?3",
            params![UNREADABLE, FAR, limit],
        )?;
        self.db.execute(
            "UPDATE posts SET body = NULL WHERE received < ?1 AND body IS NOT NULL",
            [limit],
        )?;
        self.db
            .execute("DELETE FROM invites WHERE expires <= ?1", [now as i64])?;
        if let Some(group) = &mut self.group {
            forget_old_keys(&self.db, group, now)?;
        }
        self.retry_refused()?;
        if self.stopped().is_some() {
            return Ok(());
        }
        self.together(|engine| {
            engine.ask_again()?;
            // We may have been away all that time, so ask once more before forgetting these.
            let forget = now.saturating_sub(CARRY_SECONDS * (ASK_AGAIN as u64 + 3));
            engine.db.execute(
                "DELETE FROM answered WHERE received < ?1
                 AND post NOT IN (SELECT id FROM posts WHERE state = ?2)",
                [forget as i64, ASK_ONCE_MORE],
            )?;
            engine.send_again()
        })
    }

    /// Has peers compare lists again once there is enough room for what we turned away.
    fn retry_refused(&mut self) -> Result<(), Error> {
        let since = self.date()?.saturating_sub(CARRY_SECONDS);
        for whose in self.refused.clone() {
            let used = match whose {
                Some(author) => count_from(&self.db, author, since)?,
                None => count_unknown(&self.db, true, since)?,
            };
            if used + WORTH_ASKING <= MAX_SHARE {
                self.refused.remove(&whose);
                self.compare_again = true;
            }
        }
        Ok(())
    }

    /// Whether we have had dates later than now for so long that they must be wrong, not the clock.
    fn clock_was_ahead(&self, now: u64) -> Result<bool, Error> {
        let later: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE received > ?1)
             OR EXISTS (SELECT 1 FROM epochs WHERE ended > ?1)
             OR EXISTS (SELECT 1 FROM channels WHERE deleted > ?1)
             OR EXISTS (SELECT 1 FROM to_tell WHERE since > ?1)
             OR EXISTS (SELECT 1 FROM not_heard WHERE since > ?1)
             OR EXISTS (SELECT 1 FROM invites WHERE expires > ?2)",
            [now as i64, (now + INVITE_SECONDS) as i64],
            |r| r.get(0),
        )?;
        let removed = meta_number(&self.db, REMOVED)?.unwrap_or(0);
        let heard = meta_number(&self.db, HEARD)?.unwrap_or(0);
        // Not `date`, which looks at the clock again. Another second may have begun since.
        let latest = meta_number(&self.db, LATEST)?.unwrap_or(0);
        let later = later || latest.max(removed).max(heard) > now;
        // It can go back from one wrong time to another.
        let still_ahead = self.trusted()? < now;
        let days = match still_ahead {
            true => CLOCK_DAYS,
            false => CLOCK_BACK_DAYS,
        };
        match meta(&self.db, CLOCK_BACK)? {
            Some(_) if !later => {
                self.forget_meta(&[CLOCK_BACK, CLOCK_WAIT, CLOCK_DENIED])?;
                Ok(false)
            }
            Some(_) => self.has_settled(days),
            None if later => {
                // What was counted while it was further ahead says nothing about this.
                self.forget_meta(&[CLOCK_WAIT])?;
                if !still_ahead {
                    self.forget_meta(&[CLOCK_DENIED])?;
                }
                set_meta(&self.db, CLOCK_BACK, &[])?;
                self.has_settled(days)
            }
            None => Ok(false),
        }
    }

    /// Otherwise what we stored while the clock was ahead would be kept for far too long.
    fn start_the_week_now(&self, now: u64) -> Result<(), Error> {
        let (now, invites) = (now as i64, (now + INVITE_SECONDS) as i64);
        // Those we no longer carry are not part of this week.
        self.db.execute(
            "UPDATE posts SET received = iif(body IS NULL, ?2, ?1) WHERE received > ?1",
            [now, now - CARRY_SECONDS as i64 - 1],
        )?;
        self.db
            .execute("UPDATE epochs SET ended = ?1 WHERE ended > ?1", [now])?;
        self.db.execute(
            "UPDATE answered SET received = ?1 WHERE received > ?1",
            [now],
        )?;
        self.db
            .execute("UPDATE channels SET deleted = ?1 WHERE deleted > ?1", [now])?;
        for table in ["to_tell", "not_heard"] {
            let sql = format!("UPDATE {table} SET since = ?1 WHERE since > ?1");
            self.db.execute(&sql, [now])?;
        }
        // Late messages are found by comparing these.
        self.db
            .execute("UPDATE messages SET arrived = ?1 WHERE arrived > ?1", [now])?;
        self.db.execute(
            "UPDATE invites SET expires = ?1 WHERE expires > ?1",
            [invites],
        )?;
        let now = now as u64;
        for name in [REMOVED, HEARD] {
            if meta_number(&self.db, name)?.is_some_and(|at| at > now) {
                set_meta(&self.db, name, &now.to_le_bytes())?;
            }
        }
        Ok(())
    }

    /// Asks once more for posts we still cannot read, a week after each request.
    fn ask_again(&mut self) -> Result<(), Error> {
        let now = self.trusted()?;
        let last = meta_number(&self.db, ASKED_AGAIN)?.unwrap_or(0);
        // Asks if a whole number of weeks has passed since the last time we looked.
        self.db.execute(
            "UPDATE posts SET state = ?1 WHERE state = ?2
             AND (?3 - received) / ?5 > max(0, ?4 - received) / ?5
             AND max(0, ?4 - received) / ?5 < ?6",
            params![
                ASK_ONCE_MORE,
                REQUESTED,
                now as i64,
                last as i64,
                CARRY_SECONDS as i64,
                ASK_AGAIN
            ],
        )?;
        // Someone who has told us what carried a message may have gone before they heard that we
        // still need it. So that is repeated too, until `expire` forgets what they told us.
        self.db.execute(
            "UPDATE posts SET state = ?1 WHERE state = ?2 AND id IN (
                 SELECT post FROM answered WHERE lacking = 1
                 AND (?3 - received) / ?5 > max(0, ?4 - received) / ?5
             )",
            params![
                ASK_ONCE_MORE,
                REQUESTED,
                now as i64,
                last as i64,
                CARRY_SECONDS as i64
            ],
        )?;
        set_meta(&self.db, ASKED_AGAIN, &now.to_le_bytes())?;
        self.ask_for_missing()
    }
}

/// We have given up on posts that arrived before this.
fn oldest_to_ask_for(now: u64) -> i64 {
    now.saturating_sub(CARRY_SECONDS * (ASK_AGAIN as u64 + 1)) as i64
}

/// Someone came back. They may be the author of posts we asked for while they were out, and nobody
/// else could answer. Posts we have given up on stay that way, unless their author has told us what
/// carried the message and we still lack it.
fn ask_whoever_is_back(db: &Connection, now: u64) -> Result<(), Error> {
    db.execute(
        "UPDATE posts SET state = ?1 WHERE state = ?2
         AND (received >= ?3 OR id IN (SELECT post FROM answered WHERE lacking = 1))",
        params![ASK_ONCE_MORE, REQUESTED, oldest_to_ask_for(now)],
    )?;
    Ok(())
}

/// Notes that everyone in this version of the group may know our address.
fn tell_at(log: &Log, told: &mut Vec<HeaderId>) {
    if !log.ancestors(log.tip()).any(|at| told.contains(&at)) {
        told.push(log.tip());
    }
}

#[path = "engine/moving.rs"]
mod moving;
pub use moving::{Backup, Move, Stopped};

/// The first error, unless the other one says that the app is at fault.
fn both(first: Result<(), Error>, second: Result<(), Error>) -> Result<(), Error> {
    match second {
        Err(e) if e.is_wrong_members() => Err(e),
        second => first.and(second),
    }
}

fn encode_steps(steps: &[HeaderId]) -> Vec<u8> {
    postcard::to_allocvec(steps).expect("steps always encode")
}

fn decode_steps(bytes: &[u8]) -> Result<Vec<HeaderId>, Error> {
    postcard::from_bytes(bytes).map_err(|_| Error::Damaged)
}

fn random_secret() -> Result<[u8; 32], Error> {
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).map_err(|_| Error::Random)?;
    Ok(secret)
}

fn random_in(range: Range<u64>) -> Result<u64, Error> {
    let mut random = [0; 8];
    getrandom::fill(&mut random).map_err(|_| Error::Random)?;
    Ok(range.start + u64::from_le_bytes(random) % (range.end - range.start))
}

fn is_relay(relay: &str) -> bool {
    relay.len() <= 256 && relay.starts_with("https://")
}

/// Counts what one person sent in an hour. False once that is more than `most`.
fn is_within(
    counts: &mut BTreeMap<MemberId, (u64, u32)>,
    member: MemberId,
    now: u64,
    most: u32,
) -> bool {
    let (since, count) = counts.entry(member).or_insert((now, 0));
    if now.abs_diff(*since) >= 60 * 60 {
        (*since, *count) = (now, 0);
    }
    *count = count.saturating_add(1);
    *count <= most
}

fn add_to_known(db: &Connection, members: &BTreeSet<MemberId>) -> Result<(), Error> {
    for member in members {
        db.execute(
            "INSERT OR IGNORE INTO knows_address VALUES (?1)",
            [member.0],
        )?;
    }
    Ok(())
}

/// Different people can carry an old and a new one, so they may arrive in any order.
fn save_address(
    db: &Connection,
    member: MemberId,
    endpoint: &[u8; 32],
    relay: &str,
    since: u64,
) -> Result<(), Error> {
    let row = params![member.0, endpoint, relay, since as i64];
    db.execute(
        "INSERT INTO contacts (member, endpoint, relay, since) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (member) DO UPDATE SET endpoint = ?2, relay = ?3, since = ?4
         WHERE ?4 >= since",
        row,
    )?;
    db.execute(
        "INSERT INTO addresses VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (member, endpoint) DO UPDATE SET relay = ?3, since = ?4 WHERE ?4 >= since",
        row,
    )?;
    db.execute(
        "DELETE FROM addresses WHERE member = ?1 AND endpoint NOT IN
         (SELECT endpoint FROM addresses WHERE member = ?1 ORDER BY since DESC LIMIT ?2)",
        params![member.0, EARLIER_ADDRESSES],
    )?;
    Ok(())
}

fn save_signed_address(
    db: &Connection,
    member: MemberId,
    signed: &SignedAddress,
) -> Result<(), Error> {
    let record = postcard::to_allocvec(signed).expect("addresses always encode");
    db.execute(
        "INSERT OR REPLACE INTO signed_addresses VALUES (?1, ?2, ?3)",
        params![member.0, signed.address.since as i64, record],
    )?;
    Ok(())
}

fn save_signed_name(db: &Connection, member: MemberId, signed: &SignedName) -> Result<(), Error> {
    db.execute(
        "INSERT OR REPLACE INTO signed_names VALUES (?1, ?2, ?3, ?4)",
        params![
            member.0,
            signed.name.text,
            signed.name.since as i64,
            encode(signed)
        ],
    )?;
    Ok(())
}

/// Whether a step adds someone who was added before, on any version of the log. They may have
/// written something on one that lost.
fn brings_back(log: &Log, header: &Header) -> bool {
    let this = header.id();
    let mut added = header
        .changes
        .iter()
        .filter(|c| matches!(c, Change::Add(_)));
    added.any(|c| {
        let mut others = log.iter().filter(|(id, ..)| *id != this);
        others.any(|(_, signed, _)| signed.header.changes.contains(c))
    })
}

/// The steps up to this one since a member last got fresh keys. They can read what was sent at any
/// of these.
fn readable_steps(log: &Log, position: HeaderId, member: MemberId) -> BTreeSet<HeaderId> {
    let mut steps = BTreeSet::new();
    for at in log.ancestors(position) {
        if !log
            .roster_at(at)
            .is_some_and(|r| r.members().contains(&member))
        {
            break;
        }
        steps.insert(at);
        if log.adds(at, member) {
            break;
        }
    }
    steps
}

fn random_id() -> Result<[u8; 16], Error> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| Error::Random)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It would start counting the days again on which a wrong clock could have been put right.
    #[test]
    fn a_second_that_begins_meanwhile_is_not_a_clock_that_went_back() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut engine = Engine::open_without_waiting(dir.path(), None, marks).unwrap();
        engine.expire().unwrap();
        let just_before = engine.now();
        engine.clock_offset = 1;
        assert!(!engine.clock_was_ahead(just_before).unwrap());
        assert_eq!(meta(&engine.db, CLOCK_BACK).unwrap(), None);
    }
}
