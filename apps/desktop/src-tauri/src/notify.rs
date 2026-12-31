//! Tells people about new messages while they are not looking at the chat. This decides when and
//! what. `popup.rs` hands it to Windows.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tetherless_client::{Error, Node, show::printable};
use tetherless_core::ChannelId;
use tetherless_crypto::Invite;

/// While a pop-up is probably still on the screen, another message changes it without a sound.
pub const QUIET: Duration = Duration::from_secs(10);

/// How much of a message fits in a pop-up.
const FITS: usize = 200;

/// Red and white, like other counts on the taskbar.
const RED: [u8; 4] = [196, 43, 28, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shows {
    /// Only that something came.
    Nothing,
    #[default]
    Who,
    Message,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnX {
    #[default]
    Keep,
    Quit,
}

/// Saved in the encrypted profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Settings {
    pub on: bool,
    pub sound: bool,
    pub shows: Shows,
    pub on_x: OnX,
    /// They have been told that closing the window keeps the app running.
    pub knows_x: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: true,
            sound: true,
            shows: Shows::default(),
            on_x: OnX::default(),
            knows_x: false,
        }
    }
}

impl Settings {
    /// Until they have been read, and for each one that makes no sense. They may have turned
    /// notifications off, or left out names, and must not get them back without choosing that.
    pub const UNKNOWN: Self = Self {
        on: false,
        sound: false,
        shows: Shows::Nothing,
        on_x: OnX::Keep,
        knows_x: false,
    };

    pub fn load(node: &Node) -> Result<Self, Error> {
        let saved = node.with(|e| e.settings())?;
        Ok(saved.map_or_else(Self::default, |bytes| Self::read(&bytes)))
    }

    /// What is missing gets its usual value, so more can be added.
    fn read(bytes: &[u8]) -> Self {
        fn one<T: DeserializeOwned>(saved: &Value, name: &str, usual: T, unknown: T) -> T {
            match saved.get(name) {
                Some(value) => serde_json::from_value(value.clone()).unwrap_or(unknown),
                None => usual,
            }
        }
        let saved = match serde_json::from_slice(bytes) {
            Ok(saved @ Value::Object(_)) => saved,
            _ => return Self::UNKNOWN,
        };
        let (usual, unknown) = (Self::default(), Self::UNKNOWN);
        Self {
            on: one(&saved, "on", usual.on, unknown.on),
            sound: one(&saved, "sound", usual.sound, unknown.sound),
            shows: one(&saved, "shows", usual.shows, unknown.shows),
            on_x: one(&saved, "on_x", usual.on_x, unknown.on_x),
            knows_x: one(&saved, "knows_x", usual.knows_x, unknown.knows_x),
        }
    }

    pub fn save(&self, node: &Node) -> Result<(), Error> {
        let bytes = serde_json::to_vec(self).expect("settings always encode");
        node.with(|e| e.save_settings(&bytes))
    }
}

/// What they changed on the settings page. The rest stays as it is, since the page may not have heard
/// of another change yet.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Change {
    pub on: Option<bool>,
    pub sound: Option<bool>,
    pub shows: Option<Shows>,
    pub on_x: Option<OnX>,
}

impl Change {
    pub fn make(self, settings: &mut Settings) {
        settings.on = self.on.unwrap_or(settings.on);
        settings.sound = self.sound.unwrap_or(settings.sound);
        settings.shows = self.shows.unwrap_or(settings.shows);
        settings.on_x = self.on_x.unwrap_or(settings.on_x);
    }
}

/// Where pop-ups go. Only Windows has a place for them, and tests have their own.
pub trait Popups: Send + Sync {
    /// If it fails, this says why.
    fn show(&self, popup: &Popup) -> Result<(), String>;
    fn clear(&self);
}

/// Other people's messages that this person has not read, with the late ones.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unread {
    /// How many in each channel that has any.
    pub counts: BTreeMap<ChannelId, u64>,
    /// The number of the last one to arrive, or 0.
    pub last: i64,
    /// Where that one is, who wrote it, and what.
    pub channel: Option<ChannelId>,
    pub channel_name: String,
    pub who: String,
    pub text: String,
}

impl Unread {
    pub fn count(&self) -> u64 {
        self.counts.values().sum()
    }
}

pub fn unread(node: &Node) -> Result<Unread, Error> {
    node.with(|e| {
        let mut found = Unread::default();
        for channel in e.channels() {
            let (news, late) = (e.count_news(channel.id)?, e.unseen_late(channel.id)?);
            let last = news.map_or(0, |n| n.0).max(late.map_or(0, |l| l.last));
            let count = news.map_or(0, |n| n.1) + late.map_or(0, |l| l.count);
            if count > 0 {
                found.counts.insert(channel.id, count);
            }
            if last > found.last {
                found.last = last;
                found.channel = Some(channel.id);
                found.channel_name = printable(&channel.name);
            }
        }
        // They cannot see those any more, and a pop-up that is still there goes too. The last one still
        // counts as old, so it does not pop up if they are let back in.
        if e.is_removed() {
            return Ok(Unread {
                last: found.last,
                ..Unread::default()
            });
        }
        if let Some(channel) = found.channel
            && let Some(message) = e.page(channel, Some(found.last), 0, 0)?.messages.first()
        {
            found.who = crate::view::name(e, message.author)?;
            found.text = printable(&message.text);
        }
        Ok(found)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Popup {
    pub title: String,
    pub body: String,
    pub sound: bool,
    /// Where a click leads.
    pub channel: Option<ChannelId>,
}

fn words(shows: Shows, unread: &Unread) -> (String, String) {
    let count = unread.count();
    let several = format!("{count} new messages");
    let channel = format!("# {}", unread.channel_name);
    // An invite lets anyone in, and Windows keeps what pop-ups say.
    let hide = Invite::may_be_in(&unread.text);
    match shows {
        Shows::Nothing if count > 1 => (several, String::new()),
        Shows::Nothing => ("New message".into(), String::new()),
        Shows::Message if !hide => {
            let mut text: String = unread.text.chars().take(FITS).collect();
            if text.len() < unread.text.len() {
                text.push('…');
            }
            if count > 1 {
                text += &format!(" ({count} new)");
            }
            (format!("{} in {channel}", unread.who), text)
        }
        _ if count > 1 => {
            let others = match unread.counts.len() {
                0 | 1 => String::new(),
                2 => " and another channel".into(),
                n => format!(" and {} other channels", n - 1),
            };
            (several, channel + &others)
        }
        _ => (format!("{} sent a message", unread.who), channel),
    }
}

/// What to do now.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// For each channel. The taskbar and the clock show them together.
    pub counts: BTreeMap<ChannelId, u64>,
    pub popup: Option<Popup>,
    /// Take away the pop-up that is there.
    pub clear: bool,
}

/// Remembers what they were told about.
#[derive(Default)]
pub struct Watch {
    /// The last message they were told about, or that came while they were looking. Whatever was
    /// there at the start is not news.
    told: Option<i64>,
    counts: BTreeMap<ChannelId, u64>,
    started: bool,
    popped: Option<Instant>,
}

impl Watch {
    /// `using` is the channel they are looking at.
    pub fn step(
        &mut self,
        unread: &Unread,
        using: Option<ChannelId>,
        settings: Settings,
        now: Instant,
    ) -> Step {
        let told = *self.told.get_or_insert(unread.last);
        self.told = Some(told.max(unread.last));
        // What they are looking at counts as read two seconds later. Until then, a count would only
        // flicker.
        let started = self.started;
        self.started = true;
        let mut counts = unread.counts.clone();
        if let Some(channel) = using.filter(|_| started) {
            let before = self.counts.get(&channel).copied().unwrap_or(0);
            counts.entry(channel).and_modify(|n| *n = before.min(*n));
            counts.retain(|_, n| *n > 0);
        }
        self.counts = counts.clone();
        let mut step = Step {
            counts,
            ..Default::default()
        };
        // In our window they can see the counts, so there is no pop-up about another channel either.
        if using.is_some() || unread.count() == 0 || !settings.on {
            step.clear = self.popped.take().is_some();
        } else if unread.last > told {
            let (title, body) = words(settings.shows, unread);
            let quiet = self.popped.is_some_and(|at| now.duration_since(at) < QUIET);
            step.popup = Some(Popup {
                title,
                body,
                sound: settings.sound && !quiet,
                channel: unread.channel,
            });
            self.popped = Some(now);
        }
        step
    }
}

/// What clicking the X does.
#[derive(Debug, PartialEq, Eq)]
pub enum Closes {
    /// Says first that the app keeps running.
    Tell,
    Hide,
    Quit,
}

/// `icon` is whether there is one by the clock. Without it, nobody could open a hidden window again.
/// `told` is whether the page was already asked to say so. A stuck page must not keep the window open.
pub fn closes(settings: Settings, open: bool, icon: bool, told: bool) -> Closes {
    match settings.on_x {
        OnX::Keep if !open || !icon => Closes::Quit,
        OnX::Keep if settings.knows_x || told => Closes::Hide,
        OnX::Keep => Closes::Tell,
        OnX::Quit => Closes::Quit,
    }
}

/// The digits that a count can have, and a plus. Each is three dots wide and five high.
const GLYPHS: [[u8; 5]; 11] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
    [0b000, 0b010, 0b111, 0b010, 0b000],
];

/// How wide and high the picture from `badge` is.
pub const BADGE: usize = 32;

/// Fills a circle in a picture that has four bytes for each dot.
fn circle(picture: &mut [u8], width: usize, (x, y): (usize, usize), radius: usize) {
    for (i, dot) in picture.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (across, down) = ((i % width).abs_diff(x), (i / width).abs_diff(y));
        if across * across + down * down <= radius * radius {
            dot.copy_from_slice(&RED);
        }
    }
}

/// The count that goes on the taskbar icon. There is room for one digit, so above 9 it says "9+".
pub fn badge(count: u64) -> Vec<u8> {
    let mut picture = vec![0; BADGE * BADGE * 4];
    circle(&mut picture, BADGE, (BADGE / 2, BADGE / 2), BADGE / 2 - 1);
    let (glyphs, size): (&[usize], _) = match count {
        0..=9 => (&[count as usize], 4),
        _ => (&[9, 10], 3),
    };
    let wide = (glyphs.len() * 4 - 1) * size;
    let (left, top) = ((BADGE - wide) / 2, (BADGE - 5 * size) / 2);
    for y in 0..5 * size {
        for x in 0..wide {
            let (glyph, column) = (x / size / 4, x / size % 4);
            if column < 3 && GLYPHS[glyphs[glyph]][y / size] >> (2 - column) & 1 == 1 {
                let at = ((top + y) * BADGE + left + x) * 4;
                picture[at..at + 4].copy_from_slice(&WHITE);
            }
        }
    }
    picture
}

/// Our icon with a red dot, for beside the clock.
pub fn with_dot(icon: &[u8], width: usize) -> Vec<u8> {
    let mut picture = icon.to_vec();
    let radius = width / 4;
    circle(&mut picture, width, (width - radius - 1, radius), radius);
    picture
}
