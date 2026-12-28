//! What the window is told. It gets text and short IDs, and never keys or addresses.

use serde::Serialize;
use tetherless_client::{
    Error, Node,
    show::{printable, short},
};
use tetherless_core::{MemberId, Rank};

const CLEANUP_FAILED: &str = "Old messages and keys could not be deleted. Is the disk full? It \
                              keeps trying.";
const CANNOT_SEND: &str = "Nothing can be sent, because this PC could not save it first. Is the \
                           disk full? It keeps trying.";

/// How many messages the window loads at a time.
pub const PAGE: usize = 100;

/// How far a message's time may be ahead of ours, in seconds, before we say that a clock is wrong.
const CLOCKS_DIFFER: u64 = 5 * 60;

#[derive(Debug, Default, Serialize)]
pub struct Home {
    /// Something that stops this person from chatting, in plain words.
    pub problem: Option<String>,
    /// What is wrong at the moment. Each goes away once it works again.
    pub notices: Vec<String>,
    pub can_write: bool,
    pub on_relay: bool,
    /// Us first, then by rank.
    pub people: Vec<Person>,
}

#[derive(Debug, Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub role: Option<&'static str>,
    pub you: bool,
    pub link: Link,
    /// Milliseconds there and back.
    pub ping: Option<u64>,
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
    /// The first one in the chat, when it was written by its author's clock, and when it came.
    pub first: i64,
    pub sent: u64,
    pub arrived: u64,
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
    pub state: Option<State>,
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

fn name(engine: &tetherless_client::Engine, id: MemberId) -> Result<String, Error> {
    let name = engine
        .name(id)?
        .map(|n| printable(&n).replace(['\n', '\t'], " "));
    Ok(match name {
        _ if id == engine.me() => "You".into(),
        Some(name) if !name.trim().is_empty() => name,
        _ => short(id),
    })
}

pub fn home(node: &Node) -> Result<Home, Error> {
    let connections = node.stats().connections;
    let on_relay = node.on_relay();
    let cannot_clean = node.cannot_clean();
    node.with(|e| {
        let me = e.me();
        let problem = if e.roster().is_none() {
            Some("You are not in a group yet. Buttons for making and joining one come next.")
        } else if e.will_be_added_back() {
            Some(
                "The group was changed in two places at once, which left you out for now. You can \
                 read, but not send until the app of an admin who is online adds you back. That \
                 happens by itself.",
            )
        } else if !e.is_member(me) {
            Some("You are no longer in this group. You need a new invite to come back.")
        } else if e.is_old_copy() {
            Some(
                "This profile was replaced with an older copy. You can read, but not send until \
                 the app of an admin who is online adds you back. That happens by itself.",
            )
        } else {
            None
        };
        let mut notices = Vec::new();
        if e.cannot_send() {
            notices.push(CANNOT_SEND.into());
        }
        if cannot_clean {
            notices.push(CLEANUP_FAILED.into());
        }
        for who in e.needs_update_for()? {
            notices.push(format!(
                "{} sent something that this version cannot show. It will appear once you have a newer \
                 version of Tetherless.",
                name(e, who)?
            ));
        }
        let mut people = Vec::new();
        if let Some(roster) = e.roster() {
            let mut ids: Vec<_> = roster.members().iter().copied().collect();
            ids.sort_by_key(|id| (*id != me, roster.rank(*id), *id));
            for id in ids {
                let link = connections.iter().find(|(who, _)| **who == id);
                let quality = link.and_then(|(_, q)| q.as_ref());
                people.push(Person {
                    id: short(id),
                    name: name(e, id)?,
                    role: match roster.rank(id) {
                        Rank::OWNER => Some("owner"),
                        Rank::NONE => None,
                        _ => Some("admin"),
                    },
                    you: id == me,
                    link: match (link, quality) {
                        (None, _) => Link::Off,
                        (Some(_), Some(q)) if !q.relay => Link::Direct,
                        // There are only relay connections so far.
                        (Some(_), _) => Link::Relay,
                    },
                    ping: quality.map(|q| q.delay.as_millis() as u64),
                });
            }
        }
        Ok(Home {
            can_write: problem.is_none(),
            problem: problem.map(Into::into),
            notices,
            on_relay,
            people,
        })
    })
}

/// Reads the last page. With `around`, reads that message with a page before it and a page after it,
/// so what the window holds never grows with the chat.
pub fn chat(node: &Node, around: Option<i64>) -> Result<Chat, Error> {
    node.with(|e| {
        let me = e.me();
        let found = e.page(around, PAGE, PAGE)?;
        let lines = found.messages.into_iter().map(|m| {
            Ok(Line {
                number: m.number,
                author: short(m.author),
                name: name(e, m.author)?,
                you: m.author == me,
                sent: m.sent,
                arrived: m.arrived,
                late: m.late,
                clocks_differ: m.sent > m.arrived.saturating_add(CLOCKS_DIFFER),
                text: printable(&m.text),
                state: (m.author == me).then_some(match (m.held, m.carried) {
                    (true, _) => State::Reached,
                    (false, true) => State::Waiting,
                    (false, false) => State::Stopped,
                }),
            })
        });
        let lines = lines.collect::<Result<Vec<Line>, Error>>()?;
        let news = e.news(lines.last().map(|l| l.number))?;
        Ok(Chat {
            lines,
            older: found.older,
            newer: found.newer,
            late: e.unseen_late()?.map(|l| Late {
                count: l.count,
                first: l.first,
                last: l.last,
            }),
            read: e.read()?,
            news: news.map(|n| News {
                first: n.first,
                sent: n.sent,
                arrived: n.arrived,
                last: n.last,
                below: n.below,
            }),
        })
    })
}
