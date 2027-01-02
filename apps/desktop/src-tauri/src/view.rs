//! What the window is told. It gets text and short IDs, and never keys or addresses.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tetherless_client::{
    Answered, Engine, Error, Message, Node, Unused,
    names::Names,
    node::{self, WrongClock},
    picture,
    show::{mention, printable, short, with_names},
};
use tetherless_core::{
    ChannelId, Denied, MAX_CHANNEL_NAME, MAX_CHANNELS, MemberId, Rank, Roster, is_person_name,
};
use tetherless_crypto::safety_number;
use tetherless_net::Error as NetError;

use crate::{
    locked::Asks,
    notify::{Background, Count, Settings},
};

const CLEANUP_FAILED: &str = "Old messages and keys could not be deleted. Is the disk full? It \
                              keeps trying.";
const CANNOT_SEND: &str = "Nothing can be sent, because this PC could not save it first. Is the \
                           disk full? It keeps trying.";

const CANNOT_KEEP: &str = "Messages from your friends cannot be saved on this PC, so some may be \
                           missing here. Is the disk full? Free some space, and they come by \
                           themselves.";

const WRONG_MEMBERS: &str = "A change to the group was stopped, because the member list and the \
                             encryption did not match. The group is as it was before. This is a \
                             fault in Tetherless, so please report it.";

const HEARD_NOBODY: &str = "Nobody in this group has answered for over a week. They may just be \
                            offline, or you may have been removed. If you were, you need a new \
                            invite to come back. You can use one under Settings.";

const OUR_CLOCK: &str = "Your PC\u{2019}s clock looks wrong. Your friends\u{2019} PCs have another \
                         time, more than 10 minutes from yours. Check the time, date and time zone \
                         in Windows.";

const ALONE: &str = "You are not connected to anyone in the group yet, or still hearing what changed. \
                     So nothing was changed. Try again once a friend is connected.";

/// How many messages the window loads at a time.
pub const PAGE: usize = 100;

/// How far a message's time may be ahead of ours, in seconds, before we say that a clock is wrong.
const CLOCKS_DIFFER: u64 = 5 * 60;

#[derive(Debug, Default, Serialize)]
pub struct Home {
    /// The profile is not open yet, and they have to say how. Nothing else is known then.
    pub asks: Option<Asks>,
    pub passphrase: Passphrase,
    /// This copy of the profile is not used any more. The page then shows nothing else.
    pub stopped: Option<Stopped>,
    /// They have a profile that was never in a group, so a backup can take its place.
    pub unused: bool,
    /// They can save a backup, or move to another PC.
    pub can_back_up: bool,
    /// When they last did, in seconds since 1970.
    pub backed_up: Option<u64>,
    /// They own the group and it has no admin who is staying, so nobody could add them back on another PC.
    pub needs_admin: bool,
    /// Those who moved to another PC, until this person has seen that.
    pub moves: Vec<Move>,
    /// Something that stops this person from chatting, in plain words.
    pub problem: Option<String>,
    /// What is wrong at the moment. Each goes away once it works again.
    pub notices: Vec<String>,
    pub group: Group,
    pub can_write: bool,
    pub on_relay: bool,
    /// Whom the app has heard from, before this person changes the group.
    pub company: Company,
    /// Us first, then by rank.
    pub people: Vec<Person>,
    /// Those who are no longer in the group, but whose messages or invites are still seen here.
    pub left: Vec<Left>,
    /// What they want to be called, if they chose that.
    pub my_name: Option<String>,
    /// For the owner and admins.
    pub can_invite: bool,
    /// Our own invites that nobody has used.
    pub invites: Vec<Invited>,
    /// How many of those were cancelled because the group changed, until they say they know.
    pub cancelled: u64,
    /// How often the group moved to new keys and addresses since the profile was opened.
    pub rolled: u64,
    /// The first one is always there. None unless they are in a group.
    pub channels: Vec<Channel>,
    /// For the owner and admins.
    pub can_change_channels: bool,
    /// Channels that they can bring back.
    pub deleted: Vec<Deleted>,
    /// Who has not been online for months, for those who could remove them.
    pub quiet: Vec<Quiet>,
    /// When the chat of the group they were removed from is deleted, in seconds since 1970.
    pub deletes_at: Option<u64>,
    /// What is left of a group that they left.
    pub parting: Option<Parting>,
    /// They are the only one in the group, so they can delete it.
    pub is_alone: bool,
    /// They own the group, but have the wrong keys for it, so they can delete it too.
    pub may_start_over: bool,
    /// Then nobody can give them the right ones either.
    pub is_stuck: bool,
    /// How the window looks. Nothing until the settings could be read.
    pub look: Option<Look>,
}

/// See `tetherless_client::Parting`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Parting {
    /// The chat is still here to read.
    pub keep: bool,
    /// Another member's app knows that they left.
    pub told: bool,
    /// They are off the member list.
    pub done: bool,
    /// They were an admin, so only the owner's app can take them off it.
    pub by_owner: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Look {
    pub background: Background,
    pub dim: u8,
    pub members: bool,
}

impl From<Settings> for Look {
    fn from(settings: Settings) -> Self {
        Self {
            background: settings.background,
            dim: settings.dim,
            members: settings.members,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stopped {
    /// They moved it to another PC themselves.
    Moved,
    /// The group lets another copy of it in now.
    Replaced,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Move {
    pub id: String,
    pub name: String,
    pub number: u64,
    /// When our app heard of it, in seconds since 1970.
    pub at: u64,
}

/// See `tetherless_client::node::Company`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Company {
    #[default]
    Enough,
    NoAdmin,
    Nobody,
    NobodyForLong,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Channel {
    pub id: String,
    pub name: String,
    /// Other people's messages that they have not read. Not counted while they look at this channel.
    pub unread: u64,
    /// How many of those mention or answer them.
    pub for_you: u64,
    /// They only want to be told about those.
    pub muted: bool,
    /// Messages from when they were away are missing. This is the time of the first one after those.
    pub missed: Option<u64>,
}

/// Someone to ask about. The app never removes anyone by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Quiet {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Deleted {
    pub id: String,
    pub name: String,
    /// When its messages may be deleted from this PC, in seconds since 1970.
    pub until: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Passphrase {
    /// The open profile has one.
    pub on: bool,
    /// Nothing else locks a profile on this system, so it cannot go without.
    pub always: bool,
}

/// Whether this person is in a group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    /// The profile is not open.
    #[default]
    Unknown,
    None,
    In,
    /// They were removed. The chat is hidden, and deleted at `Home::deletes_at`. Until then, they get
    /// it back if they are let in again.
    Removed,
    /// They left it themselves. See `Home::parting`.
    Left,
}

/// An unused invite. What is in it never goes to the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Invited {
    pub id: String,
    pub number: i64,
    /// Seconds since 1970.
    pub expires: u64,
}

#[derive(Debug, Serialize)]
pub struct Made {
    #[serde(flatten)]
    pub invite: Invited,
    pub copied: bool,
}

#[derive(Debug, Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    /// The name could be mistaken for someone else's, so the page shows the ID beside it.
    pub unclear: bool,
    /// `name` is a private nickname.
    pub nicknamed: bool,
    /// What they call themselves.
    pub chosen: Option<String>,
    /// Another text for each picture they choose, or nothing if they have none. See `picture`.
    pub picture: Option<String>,
    pub role: Option<&'static str>,
    pub you: bool,
    /// They asked to be taken off the list, which an admin's app will do.
    pub leaving: bool,
    /// They compared codes.
    pub checked: bool,
    /// The digits to compare. None for ourselves.
    pub number: Option<String>,
    /// What those in the group whom this person let in are called, without ourselves.
    pub invited: Vec<String>,
    /// The same for those whom they may have let in. The app cannot tell, but it might be no accident.
    pub maybe_invited: Vec<String>,
    /// Who let them in, if we know for certain.
    pub invited_by: Option<String>,
    pub link: Link,
    /// Milliseconds there and back.
    pub ping: Option<u64>,
    /// What this person may do about them now.
    pub can: Vec<MemberChange>,
    /// Doing it also undoes recent changes that our app cannot use, by them or someone else.
    pub undoes: bool,
}

/// See `Person`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Left {
    pub id: String,
    pub name: String,
    pub unclear: bool,
    pub nicknamed: bool,
    pub chosen: Option<String>,
    pub picture: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemberChange {
    /// Makes them an admin, below the others.
    Promote,
    Demote,
    Remove,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Link {
    Off,
    Relay,
    Direct,
}

#[derive(Debug, Default, Serialize)]
pub struct Chat {
    pub lines: Vec<Line>,
    /// Whether there are more before these.
    pub older: bool,
    /// Whether there are more after these.
    pub newer: bool,
    /// Messages that went above others, if the person has not been shown them yet.
    pub late: Option<Late>,
    /// The person has read every message up to this number.
    pub read: i64,
    /// Other people's messages that they have not read, without the late ones.
    pub news: Option<News>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct News {
    /// The first one in the chat.
    pub first: i64,
    /// The last one that came. Reading to the end of the chat covers all up to this.
    pub last: i64,
    /// How many come after `lines`.
    pub below: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Late {
    pub count: u64,
    /// The one furthest up.
    pub first: i64,
    /// The last one that came. Seeing the notice covers all up to this.
    pub last: i64,
}

#[derive(Debug, Serialize)]
pub struct Line {
    pub number: i64,
    pub author: String,
    pub name: String,
    /// See `Person::unclear`.
    pub unclear: bool,
    pub you: bool,
    /// Seconds since 1970, by the author's clock.
    pub sent: u64,
    /// When it reached this PC.
    pub arrived: u64,
    /// It went above messages that were already here.
    pub late: bool,
    /// It says that it was written in the future, so one of the two clocks is wrong.
    pub clocks_differ: bool,
    pub text: String,
    /// There is more to it, which needs a newer version.
    pub partly: bool,
    /// Whom the text mentions.
    pub mentions: Vec<Mention>,
    pub answers: Option<Quote>,
    /// Someone mentions or answers them.
    pub for_you: bool,
    pub state: Option<State>,
}

/// Where the text has `code`, the page shows the name.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Mention {
    pub code: String,
    pub name: String,
    pub you: bool,
}

/// The start of the message that another one answers, as it is on this PC.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Quote {
    /// Nothing else is known if this is missing.
    pub number: Option<i64>,
    pub name: String,
    pub text: String,
}

/// How far one of our own messages has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Reached,
    /// Nobody confirmed it, and it is no longer being sent.
    Stopped,
}

/// How the page calls a channel. Its name can change, and two can have the same one for a while.
pub fn channel_id(id: ChannelId) -> String {
    id.0.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn channel(id: &str) -> Result<ChannelId, Error> {
    let byte = |n: usize| {
        id.get(2 * n..2 * n + 2)
            .and_then(|b| u8::from_str_radix(b, 16).ok())
    };
    let bytes: Option<Vec<u8>> = (0..16).map(byte).collect();
    let found = bytes.and_then(|b| Some(ChannelId(b.try_into().ok()?)));
    found
        .filter(|c| channel_id(*c) == id)
        .ok_or(Error::NoChannel)
}

/// What to call someone in a sentence, with their code if the name could be someone else's.
pub fn name(engine: &Engine, id: MemberId) -> Result<String, Error> {
    Ok(Names::load(engine)?.of(id).whole())
}

fn all(names: &Names, people: &[MemberId]) -> Vec<(MemberId, String)> {
    let people = people.iter();
    people.map(|id| (*id, names.of(*id).whole())).collect()
}

/// What a message says, with names instead of codes.
pub fn text(e: &Engine, m: &Message) -> Result<String, Error> {
    let names = Names::load(e)?;
    Ok(with_names(&printable(&m.text), &all(&names, &m.mentions)))
}

/// What we want to be called. Everyone in the group is told.
pub fn set_my_name(node: &Node, name: &str) -> Result<(), Error> {
    node.with(|e| e.set_my_name(name))
}

/// Reads the part of a picture that the page chose: `x,y,side`.
pub fn part(text: &str) -> Option<picture::Part> {
    let mut numbers = text.split(',').map(|n| n.parse().ok());
    let mut next = || numbers.next().flatten();
    let part = picture::Part {
        x: next()?,
        y: next()?,
        side: next()?,
    };
    numbers.next().is_none().then_some(part)
}

/// What we look like, as `picture::make` returned it, or nothing. Everyone in the group is told.
pub fn set_my_picture(node: &Node, image: Option<Vec<u8>>) -> Result<(), Error> {
    node.with(|e| e.set_my_picture(image))
}

/// The picture of someone who is or was in the group, drawn again so that nothing they sent reaches
/// the page as it was. Empty if they have none.
pub fn picture(node: &Node, id: &str) -> Result<Vec<u8>, Error> {
    let sent = node.with(|e| {
        let pictured = e.pictured()?;
        let mut found = pictured.keys().filter(|m| short(**m) == id);
        match (found.next(), found.next()) {
            (Some(who), None) => e.picture(*who),
            _ => Ok(None),
        }
    })?;
    sent.map_or(Ok(Vec::new()), |sent| picture::redraw(&sent))
}

/// A private nickname for someone, or none if it is empty. Nobody else is told. They may have left.
pub fn set_nickname(node: &Node, id: &str, name: &str) -> Result<(), Error> {
    let name = name.trim();
    if !name.is_empty() && !is_person_name(name) {
        return Err(Error::BadName);
    }
    node.with(|e| {
        let here = member(e, id)?;
        let left = e.people_who_left()?;
        let mut found = here
            .into_iter()
            .chain(left.into_iter().filter(|m| short(*m) == id));
        match (found.next(), found.next()) {
            (Some(who), None) => e.set_name(who, name),
            _ => Err(Error::UnknownPerson),
        }
    })
}

/// The page only knows the start of an ID. Never guess whom they meant.
fn member(e: &Engine, id: &str) -> Result<Option<MemberId>, Error> {
    let roster = e.roster().ok_or(Error::NotMember)?;
    let mut found = roster.members().iter().filter(|m| short(**m) == id);
    let who = found.next().copied();
    match found.next() {
        Some(_) => Err(Error::UnknownPerson),
        None => Ok(who),
    }
}

fn quote(names: &Names, answers: &Answered) -> Quote {
    match answers {
        Answered::Missing => Quote {
            number: None,
            name: String::new(),
            text: String::new(),
        },
        Answered::Here {
            number,
            author,
            text,
            mentions,
        } => Quote {
            number: Some(*number),
            name: names.of(*author).whole(),
            text: with_names(&printable(text), &all(names, mentions)),
        },
    }
}

/// Whether they are in no group, and were not removed from one either. While they join, what we have so
/// far is from before they were let in.
pub fn is_out(e: &Engine) -> bool {
    let waits = e.is_joining() || !e.is_member(e.me()) && !e.is_removed();
    e.roster().is_none() || !e.was_let_in() && !e.will_be_added_back() && waits
}

pub fn home(node: &Node) -> Result<Home, Error> {
    let connections = node.stats().connections;
    let on_relay = node.on_relay();
    let cannot_clean = node.cannot_clean();
    let heard_nobody = node.heard_nobody();
    let cannot_connect = node.cannot_connect();
    let company = match node.company() {
        node::Company::Enough => Company::Enough,
        node::Company::NoAdmin => Company::NoAdmin,
        node::Company::Nobody => Company::Nobody,
        node::Company::NobodyForLong => Company::NobodyForLong,
    };
    let wrong_clock = node.wrong_clock();
    node.with(|e| {
        let me = e.me();
        let names = Names::load(e)?;
        let name = |id| names.of(id).whole();
        let mut group = Group::In;
        let changed;
        let belongs = e.is_member(me) || e.will_be_added_back();
        let caught;
        let blocks = e.held_up_by();
        let mut suspects = Vec::new();
        for who in &blocks {
            suspects.push(name(*who));
        }
        let suspects = suspects.join(" or ");
        let stopped = e.stopped().map(|why| match why {
            tetherless_client::Stopped::Retired => Stopped::Moved,
            tetherless_client::Stopped::Replaced => Stopped::Replaced,
        });
        // The copy that took the place of this one has undone that.
        let parting = e.parting()?.filter(|_| stopped.is_none());
        let problem = if is_out(e) {
            group = Group::None;
            Some("You are not in a group yet.")
        } else if let Some(parting) = parting {
            group = Group::Left;
            Some(match (parting.done, parting.told) {
                (true, _) => "You left this group, and are off its member list.",
                (false, true) if e.my_rank() != Rank::NONE => {
                    "You left this group. Your friends' apps know, and the owner's app will take you \
                     off the member list."
                }
                (false, true) => {
                    "You left this group. Your friends' apps know, and an admin's app will take you \
                     off the member list."
                }
                (false, false) => {
                    "You left this group, but nobody's app has heard it yet. Keep Tetherless open \
                     until a friend is online."
                }
            })
        } else if let Some(who) = e.cannot_follow()
            && belongs
        {
            let undo = match blocks.is_empty() {
                true => String::new(),
                false => format!(
                    " If you do not trust {suspects}, you can remove them or take away their admin \
                     role under Members. Then you can go on now."
                ),
            };
            changed = format!(
                "{} changed the group with a newer version of Tetherless. You can read, but not send \
                 or invite anyone until you have it too.{undo}",
                name(who)
            );
            Some(changed.as_str())
        } else if e.will_be_added_back() {
            Some(
                "The group was changed in two places at once, which left you out for now. You can \
                 read, but not send until the app of an admin who is online adds you back. That \
                 happens by itself.",
            )
        } else if e.is_removed() {
            group = Group::Removed;
            Some("You are no longer in this group. You need a new invite to come back.")
        } else if stopped.is_some() {
            Some("This profile moved to another PC, so this copy is not used any more.")
        } else if e.is_stuck() {
            Some(
                "Because of a fault in Tetherless, this PC does not have the right keys for your \
                 group. You can read, but not send. Only an admin's app could give you new keys, and \
                 your group has no admin who is staying, so you need to make a new group. First \
                 delete this one at the end of Settings. Please report this.",
            )
        } else if e.may_start_over() {
            Some(
                "Because of a fault in Tetherless, this PC does not have the right keys for your \
                 group. You can read, but not send until the app of an admin who is online gives you \
                 new ones. That happens by itself. If no admin will ever be online again, you can \
                 delete this group at the end of Settings and make a new one. Please report this.",
            )
        } else if e.has_wrong_keys() {
            Some(
                "Because of a fault in Tetherless, this PC does not have the right keys for your \
                 group. You can read, but not send until the app of an admin who is online gives you \
                 new ones. That happens by itself. Please report this.",
            )
        } else if (e.is_moving() || e.is_old_copy()) && e.nobody_could_add_us_back() {
            Some(
                "You can read, but not send. Only an admin can let this PC in, and your group has \
                 no admin who is staying. If you still have your other PC, make someone an admin \
                 there.",
            )
        } else if e.is_coming_back() {
            Some(
                "You are coming back to this group. You can read, but not send until the app of an \
                 admin who is online adds you back. That happens by itself.",
            )
        } else if e.is_moving() {
            Some(
                "Your profile is on this PC now. You can read, but not send until the app of an \
                 admin who is online lets this PC in. That happens by itself.",
            )
        } else if e.is_old_copy() {
            Some(
                "This profile was replaced with an older copy. You can read, but not send until \
                 the app of an admin who is online adds you back. That happens by itself.",
            )
        } else if !e.is_current() {
            // They are on the member list, but do not have the group's keys.
            let undo = match blocks.is_empty() {
                true => String::new(),
                false => format!(
                    " If it stays like this, a change by {suspects} may be broken. If you do not \
                     trust them, you can remove them or take away their admin role under Members."
                ),
            };
            caught = format!(
                "The group was changed in two places at once, and your app is still catching up. \
                 You can read, but not send or invite anyone yet. That happens by itself once an \
                 admin is online.{undo}"
            );
            Some(caught.as_str())
        } else {
            None
        };
        let mut notices = Vec::new();
        // Nothing about the others can change here.
        let goes_on = stopped.is_none();
        if e.cannot_send() && goes_on {
            notices.push(CANNOT_SEND.into());
        }
        if cannot_clean {
            notices.push(CLEANUP_FAILED.into());
        }
        if e.cannot_keep() {
            notices.push(CANNOT_KEEP.into());
        }
        // If our keys are wrong, they are told that instead.
        if e.wrong_members() && !e.has_wrong_keys() && goes_on && belongs {
            notices.push(WRONG_MEMBERS.into());
        }
        // Nothing about a group they are out of is of use to them, or theirs to see.
        let removed = matches!(group, Group::Removed | Group::Left);
        let outdated = match removed {
            true => Vec::new(),
            false => e.needs_update_for()?,
        };
        if heard_nobody && !removed && belongs && goes_on {
            notices.push(HEARD_NOBODY.into());
        }
        match &wrong_clock {
            Some(WrongClock::Ours) if !removed && goes_on => notices.push(OUR_CLOCK.into()),
            Some(WrongClock::Someones(who)) if !removed && goes_on => {
                let who: Vec<_> = who.iter().map(|id| name(*id)).collect();
                notices.push(clocks_apart(&who));
            }
            _ => {}
        }
        for who in cannot_connect.iter().filter(|_| !removed && goes_on) {
            notices.push(format!(
                "You and {} have versions of Tetherless that cannot connect. One of you needs to \
                 update.",
                name(*who)
            ));
        }
        for who in outdated {
            notices.push(format!(
                "{} sent something that this version cannot show. It will appear once you have a newer \
                 version of Tetherless.",
                name(who)
            ));
        }
        let mut people = Vec::new();
        let pictured = e.pictured()?;
        let inviters = e.inviters();
        let maybe = e.maybe_invited();
        if let Some(roster) = e.roster().filter(|_| !removed) {
            let mut ids: Vec<_> = roster.members().iter().copied().collect();
            ids.sort_by_key(|id| (*id != me, roster.rank(*id), *id));
            for id in ids {
                let link = connections.iter().find(|(who, _)| **who == id);
                let quality = link.and_then(|(_, q)| q.as_ref());
                let called = names.of(id);
                people.push(Person {
                    id: short(id),
                    name: called.name,
                    unclear: called.code.is_some(),
                    nicknamed: names.nickname(id).is_some(),
                    chosen: names.chosen(id).map(Into::into),
                    picture: pictured.get(&id).map(u64::to_string),
                    role: match roster.rank(id) {
                        Rank::OWNER => Some("owner"),
                        Rank::NONE => None,
                        _ => Some("admin"),
                    },
                    you: id == me,
                    leaving: e.is_leaving(id),
                    checked: e.is_verified(id)?,
                    number: (id != me).then(|| safety_number(me, id)),
                    invited: inviters
                        .iter()
                        .filter(|(them, by)| **by == id && **them != me)
                        .map(|(them, _)| name(*them))
                        .collect(),
                    maybe_invited: maybe
                        .get(&id)
                        .into_iter()
                        .flatten()
                        .filter(|them| **them != me && **them != id)
                        .map(|them| name(*them))
                        .collect(),
                    invited_by: inviters.get(&id).map(|by| name(*by)),
                    link: match (link, quality) {
                        (None, _) => Link::Off,
                        (Some(_), Some(q)) if !q.relay => Link::Direct,
                        // There are only relay connections so far.
                        (Some(_), _) => Link::Relay,
                    },
                    ping: quality.map(|q| q.delay.as_millis() as u64),
                    can: match problem.is_none() || blocks.contains(&id) {
                        true => changes_to(roster, me, id),
                        false => Vec::new(),
                    },
                    undoes: blocks.contains(&id),
                });
            }
        }
        let mut left = Vec::new();
        if group == Group::In {
            for id in e.people_who_left()? {
                let called = names.of(id);
                left.push(Left {
                    id: short(id),
                    name: called.name,
                    unclear: called.code.is_some(),
                    nicknamed: names.nickname(id).is_some(),
                    chosen: names.chosen(id).map(Into::into),
                    picture: pictured.get(&id).map(u64::to_string),
                });
            }
        }
        let mut moves = Vec::new();
        for moved in e.new_moves()?.iter().filter(|_| group == Group::In) {
            moves.push(Move {
                id: short(moved.member),
                name: name(moved.member),
                number: moved.number,
                at: moved.noted,
            });
        }
        let can_invite = problem.is_none() && e.my_rank() != Rank::NONE;
        let channels = match group {
            Group::In => e.channels(),
            Group::Left if parting.is_some_and(|p| p.keep) => e.channels(),
            _ => &[],
        };
        let missed = match group {
            Group::In if stopped.is_none() => e.missed()?,
            _ => Vec::new(),
        };
        let quiet = match problem {
            None => e.quiet_members(),
            Some(_) => Vec::new(),
        };
        let deleted = match can_invite {
            true => e.deleted_channels()?,
            false => Vec::new(),
        };
        let invites = match can_invite {
            true => e.unused_invites()?.iter().map(listed).collect(),
            false => Vec::new(),
        };
        Ok(Home {
            asks: None,
            passphrase: Passphrase::default(),
            stopped: stopped.filter(|_| group == Group::In),
            unused: group == Group::None && e.is_unused(),
            can_back_up: problem.is_none() && group == Group::In,
            backed_up: e.last_backup()?,
            needs_admin: e.nobody_could_add_us_back(),
            moves,
            group,
            can_invite,
            invites,
            cancelled: match removed {
                true => 0,
                false => e.cancelled_invites()?,
            },
            can_write: problem.is_none(),
            problem: problem.map(Into::into),
            notices,
            on_relay,
            company,
            people,
            left,
            my_name: names.chosen(me).map(Into::into),
            rolled: e.renewed(),
            channels: channels
                .iter()
                .map(|c| {
                    Ok(Channel {
                        id: channel_id(c.id),
                        name: printable(&c.name),
                        unread: 0,
                        for_you: 0,
                        muted: e.is_muted(c.id)?,
                        missed: missed.iter().find(|(id, _)| *id == c.id).map(|(_, at)| *at),
                    })
                })
                .collect::<Result<_, Error>>()?,
            can_change_channels: can_invite,
            quiet: quiet
                .iter()
                .map(|id| Quiet {
                    id: short(*id),
                    name: name(*id),
                })
                .collect(),
            deleted: deleted
                .iter()
                .map(|c| Deleted {
                    id: channel_id(c.id),
                    name: printable(&c.name),
                    until: c.until,
                })
                .collect(),
            deletes_at: e.deletes_at()?,
            parting: parting.map(|p| Parting {
                keep: p.keep,
                told: p.told,
                done: p.done,
                by_owner: e.my_rank() != Rank::NONE,
            }),
            is_alone: e.is_alone(),
            may_start_over: e.may_start_over(),
            is_stuck: e.is_stuck(),
            look: None,
        })
    })
}

/// The start of its fingerprint is enough to tell our own apart, and nobody can join with it.
fn listed(unused: &Unused) -> Invited {
    let id = unused.fingerprint[..8].iter();
    Invited {
        id: id.map(|b| format!("{b:02x}")).collect(),
        number: unused.number,
        expires: unused.expires,
    }
}

/// Makes an invite. Also returns its text, which is never kept or shown to the page.
pub fn invite(node: &Node) -> Result<(Invited, String), Error> {
    node.with(|e| {
        let invite = e.create_invite()?;
        let mark = invite.secret.fingerprint();
        let unused = e.unused_invites()?;
        let made = unused.iter().find(|i| i.fingerprint == mark);
        Ok((listed(made.ok_or(Error::Damaged)?), invite.to_text()))
    })
}

fn changes_to(roster: &Roster, me: MemberId, id: MemberId) -> Vec<MemberChange> {
    let (mine, theirs) = (roster.rank(me), roster.rank(id));
    let mut can = Vec::new();
    if mine == Rank::OWNER && id != me {
        can.push(match theirs {
            Rank::NONE => MemberChange::Promote,
            _ => MemberChange::Demote,
        });
    }
    if id != me && roster.may_remove(mine, id) {
        can.push(MemberChange::Remove);
    }
    can
}

/// Two clocks differ, and nobody can tell whose is wrong. `who` is everyone else who is connected.
fn clocks_apart(who: &[String]) -> String {
    match who {
        [one] => format!(
            "Your PC and {one}\u{2019}s have different times, more than 10 minutes apart. One of the \
             two clocks is wrong. Check the time, date and time zone on both."
        ),
        _ => format!(
            "Nobody who is connected has the same time as your PC, give or take 10 minutes, and they do \
             not agree with each other either. Check the time, date and time zone on your PC, and on \
             those of {}.",
            who.join(" and ")
        ),
    }
}

/// Changes who is in the group, who is an admin or which channels there are, as a person asked for. Not
/// while nobody else would hear of it, since someone may be changing the group at the same time. What
/// the app does by itself, such as letting in someone with an invite, does not go through this.
pub fn change_group<T>(
    node: &Node,
    work: impl FnOnce(&Node) -> Result<T, Error>,
) -> Result<T, Error> {
    match node.company() {
        node::Company::Nobody => Err(Error::Alone),
        _ => work(node),
    }
}

/// Notes whether they compared the digits with someone, and those were the same. `number` is what the
/// page showed, so this can only be about that person. Nobody else is told.
pub fn set_checked(node: &Node, id: &str, number: &str, checked: bool) -> Result<(), Error> {
    node.with(|e| {
        let who = member(e, id)?.ok_or(Error::UnknownPerson)?;
        if who == e.me() || safety_number(e.me(), who) != number {
            return Err(Error::UnknownPerson);
        }
        e.set_verified(who, checked)
    })
}

/// Does nothing if it is already so, as when someone else was faster. `undoes` is whether they were
/// told that it undoes something.
pub fn change_member(
    node: &Node,
    id: &str,
    change: MemberChange,
    undoes: bool,
) -> Result<(), Error> {
    node.with(|e| {
        let Some(who) = member(e, id)? else {
            return Ok(());
        };
        let roster = e.roster().ok_or(Error::NotMember)?;
        // It came after they were asked. The page asks again, with the warning.
        if !e.held_up_by().is_empty() && !undoes {
            return Err(Error::Behind);
        }
        let mut admins = roster.admins().to_vec();
        match change {
            MemberChange::Remove => return e.remove(who),
            MemberChange::Promote if !admins.contains(&who) => admins.push(who),
            MemberChange::Demote if admins.contains(&who) => admins.retain(|a| *a != who),
            _ => return Ok(()),
        }
        e.set_admins(admins)
    })
}

/// They were told that someone moved.
pub fn saw_move(node: &Node, id: &str, number: u64) -> Result<(), Error> {
    node.with(|e| {
        let moves = e.new_moves()?;
        for moved in moves.iter().filter(|m| short(m.member) == id) {
            e.saw_move(moved.member, number)?;
        }
        Ok(())
    })
}

/// Does nothing if it was used or has expired in the meantime.
pub fn cancel_invite(node: &Node, id: &str) -> Result<(), Error> {
    node.with(|e| {
        let unused = e.unused_invites()?;
        match unused.iter().find(|i| listed(i).id == id) {
            Some(found) => e.cancel_invite(&found.fingerprint),
            None => Ok(()),
        }
    })
}

/// Why something other than joining did not work.
pub fn why_not(error: &Error) -> String {
    match error {
        Error::Offline => {
            "You are not connected to a relay yet, and an invite needs one. Try again \
                           in a moment."
                .into()
        }
        Error::Alone => ALONE.into(),
        Error::NotAdmin => "Only the owner and admins can invite people.".into(),
        Error::OldGroup => {
            "Nobody new can join this group, because an older version of Tetherless changed it in a \
             way that is no longer allowed. To invite people, someone has to make a new group."
                .into()
        }
        Error::Denied(Denied::NotRemovable) => "Only the owner can remove an admin.".into(),
        Error::Denied(Denied::BadChannelName) => format!(
            "A channel needs a name with a letter or number in it, and at most {MAX_CHANNEL_NAME} \
             characters."
        ),
        Error::Denied(Denied::TooManyChannels) => {
            format!("A group can have {MAX_CHANNELS} channels at most. Delete one first.")
        }
        Error::BadName => format!(
            "A name needs a letter or number in it, and at most {MAX_CHANNEL_NAME} characters. Some \
             signs that cannot be seen are not allowed, and a few emoji have those in them."
        ),
        Error::NoAdmin => "Only an admin can let you in on another PC, and your group has no \
                           admin who is staying. Make someone else an admin under Members first."
            .into(),
        Error::Stopped => "Your profile moved to another PC, so this copy is not used any more.".into(),
        Error::BadPicture => {
            "Tetherless cannot read this file. Choose a JPG, PNG or WebP picture. An iPhone photo \
             may be a HEIC file, which has to be saved as a JPG first."
                .into()
        }
        Error::LargePicture => {
            "This picture is too large. It can be up to 25 MB, 30,000 dots wide or high, and about 110 \
             million dots in all."
                .into()
        }
        Error::NameTaken => "There is already a channel with this name.".into(),
        Error::NoChannel => "This channel was deleted.".into(),
        Error::NoMessage => "The message you are answering is not here any more.".into(),
        Error::Behind => {
            "The group has just changed, and your app is still catching up. Try again \
                          in a moment."
                .into()
        }
        // Nobody in a group has the button, but joining may have stopped after the first steps came.
        Error::AlreadyInCommunity => "You have already begun to join a group, so you cannot make \
                                      one here. Choose Join a group, and use an invite to that \
                                      group."
            .into(),
        e if e.is_wrong_members() => {
            "Nothing was changed. The member list and the encryption did not match, so Tetherless \
             stopped this. It is a fault in the app, so please report it."
                .into()
        }
        e if e.is_storage() => {
            format!("This could not be saved. Is the disk full? The app says: {e}")
        }
        e => format!("This did not work: {e}"),
    }
}

/// What to do about it is different for each, so they must not be mixed up.
pub fn why_not_joined(error: &Error, on_relay: bool) -> String {
    let why = match error {
        Error::NeedsUpdate
        | Error::OtherVersion
        | Error::Crypto(tetherless_crypto::Error::NewerInvite) => {
            "This group uses a newer version of Tetherless than yours or your friend's. Once you both \
             have the newest version, click Join again. The invite still works until it expires."
        }
        Error::Crypto(tetherless_crypto::Error::BadInvite) | Error::Net(NetError::BadAddress) => {
            "This invite is not complete. Copy the whole invite and paste it again."
        }
        Error::Expired => "This invite has expired. Ask your friend for a new one.",
        Error::Refused => {
            "This invite was already used or cancelled. Ask your friend for a new one."
        }
        Error::NoAnswer if !on_relay => {
            "You are not connected to a relay, so your friend's app cannot be reached. Check your \
             internet connection, then click Join again. The invite still works."
        }
        Error::NoAnswer => {
            "Your friend's app did not answer. Ask them to open Tetherless, then click Join again. \
             The invite still works."
        }
        Error::NotAdmitted => {
            "Your friend's app answered, but could not let you in yet. Wait a moment, then click \
             Join again."
        }
        Error::Net(NetError::UntrustedRelay) => {
            "This invite uses a relay that this app does not trust, so it cannot be used."
        }
        Error::AlreadyInCommunity => {
            "This invite is for a different group. For now, the app can only be in one. If you left \
             the other one or were removed from it, go back and delete what is left of it first."
        }
        other => return why_not(other),
    };
    why.into()
}

/// Reads the last page of a channel. With `around`, reads that message with a page before it and a page after it,
/// so what the window holds never grows with the chat.
///
/// `read` is the last message that the window knows they have read. It may not be saved yet.
/// What they have not read. Counted elsewhere, since it depends on what they are looking at.
pub fn add_counts(home: &mut Home, counts: &BTreeMap<ChannelId, Count>) {
    for (id, count) in counts {
        let id = channel_id(*id);
        if let Some(channel) = home.channels.iter_mut().find(|c| c.id == id) {
            channel.unread = count.all;
            channel.for_you = count.for_you;
        }
    }
}

/// `answers` is the number of a message in the same channel.
pub fn send(node: &Node, id: &str, text: &str, answers: Option<i64>) -> Result<(), Error> {
    node.answer(channel(id)?, text, answers)
}

/// They know that messages from when they were away are missing there.
pub fn saw_missed(node: &Node, id: &str) -> Result<(), Error> {
    let id = channel(id)?;
    node.with(|e| e.saw_missed(id))
}

/// They say that someone who was away for months is still part of the group. Nobody else is told.
pub fn still_here(node: &Node, id: &str) -> Result<(), Error> {
    node.with(|e| match member(e, id)? {
        Some(who) => e.still_here(who),
        None => Ok(()),
    })
}

/// Nobody else is told.
pub fn mute(node: &Node, id: &str, muted: bool) -> Result<(), Error> {
    let id = channel(id)?;
    node.with(|e| e.mute(id, muted))
}

pub fn chat(
    node: &Node,
    channel: ChannelId,
    around: Option<i64>,
    read: i64,
) -> Result<Chat, Error> {
    node.with(|e| {
        let me = e.me();
        let read = read.max(e.read(channel)?);
        // It may have been deleted just now. The page leaves it once it hears that.
        let hidden = match e.parting()? {
            Some(parting) => !parting.keep,
            None => e.is_removed(),
        };
        if hidden || !e.channels().iter().any(|c| c.id == channel) {
            return Ok(Chat {
                read,
                ..Chat::default()
            });
        }
        let found = e.page(channel, around, PAGE, PAGE)?;
        let names = Names::load(e)?;
        let lines = found.messages.into_iter().map(|m| Line {
            number: m.number,
            author: short(m.author),
            unclear: names.of(m.author).code.is_some(),
            name: names.of(m.author).name,
            you: m.author == me,
            sent: m.sent,
            arrived: m.arrived,
            late: m.late,
            clocks_differ: m.sent > m.arrived.saturating_add(CLOCKS_DIFFER),
            text: printable(&m.text),
            partly: m.partly,
            mentions: all(&names, &m.mentions)
                .into_iter()
                .map(|(id, name)| Mention {
                    code: mention(id),
                    name,
                    you: id == me,
                })
                .collect(),
            answers: m.answers.as_ref().map(|a| quote(&names, a)),
            for_you: m.for_me.is_some(),
            state: (m.author == me).then_some(match (m.held, m.carried) {
                (true, _) => State::Reached,
                (false, true) => State::Waiting,
                (false, false) => State::Stopped,
            }),
        });
        let lines: Vec<Line> = lines.collect();
        let news = e.news_after(channel, read, lines.last().map(|l| l.number))?;
        Ok(Chat {
            lines,
            older: found.older,
            newer: found.newer,
            late: e.unseen_late(channel)?.map(|l| Late {
                count: l.count,
                first: l.first,
                last: l.last,
            }),
            read,
            news: news.map(|n| News {
                first: n.first,
                last: n.last,
                below: n.below,
            }),
        })
    })
}
