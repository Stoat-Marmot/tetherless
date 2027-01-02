//! Runs an engine over real connections: finds members, passes items on, and does repairs.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tetherless_core::{ChannelId, HeaderId, MemberId, Rank};
use tetherless_crypto::{ConnectionProof, Invite, InviteSecret, Newcomer, Side};
use tetherless_net::{Link, Monitor, Net, Reader, Refusal, Relays, Writer};
use tokio::{
    sync::{Notify, Semaphore, broadcast, mpsc},
    task::JoinSet,
    time::{interval, sleep, timeout},
};

use crate::{
    Contact, Engine, Error, Event, Item, PostId, Stats, backoff::Backoff, engine::MAX_LISTED,
};

const HANDSHAKE_WAIT: Duration = Duration::from_secs(20);
const JOIN_WAIT: Duration = Duration::from_secs(60);
/// Largest frame before a peer has proved who they are.
const MAX_HELLO: usize = 32 * 1024;
const MAX_FRAME: usize = 8 * 1024 * 1024;
const _: () = assert!(MAX_LISTED * size_of::<PostId>() + 16 < MAX_FRAME);
const MAX_HANDSHAKES: usize = 32;
/// A peer this many bytes behind on reading is disconnected, and catches up when it returns.
const MAX_QUEUE: usize = 32 * 1024 * 1024;
/// Older items are only added while less than this is waiting, so new ones are not held up.
const ROOM: usize = 2 * 1024 * 1024;
/// Two people may dial each other at once, and an old connection may not have ended yet.
const MAX_LINKS_EACH: usize = 3;
/// Time to wait after an answer that sent something, and after every few that did not. Catching
/// up takes three.
const ANSWER_PAUSE: Duration = Duration::from_secs(1);
const QUICK_ANSWERS: u32 = 4;
/// How often old data is deleted, in seconds, and how soon to try again if that fails.
const CLEAN_EVERY: u64 = 60 * 60;
const CLEAN_AGAIN: u64 = 60;
/// How long what is left of a group that we left stays after we hear that we are out.
const DELETE_LEFT_AFTER: Duration = Duration::from_secs(10);
/// How often to ask one peer for what we lack, in seconds.
const ASKING_AGAIN: Backoff = Backoff::new(1, 60);
/// How long to give the other members to connect before letting someone in. Well under `JOIN_WAIT`, or
/// they would have given up by then.
const CATCH_UP_WAIT: Duration = Duration::from_secs(10);
/// How long the app must have run without hearing from anyone before a removed person's chat may go
/// anyway, much later. They may have only just opened it.
const UNHEARD_WAIT: Duration = Duration::from_secs(10 * 60);
/// `chores` looks four times a second, so after a gap this long the PC was asleep.
const SLEPT: Duration = Duration::from_secs(5);
/// How long an old address still answers once it is not needed, so that those who are connected to it
/// hear why it goes.
const OLD_ADDRESS_WAIT: Duration = Duration::from_secs(5);
/// How much longer the last one answers at most if the new one has no relay yet. Until then, nobody
/// could reach us, and the window would say that we are not connected.
const NEW_ADDRESS_WAIT: Duration = Duration::from_secs(2 * 60);
/// How long we go back to an old address for. Longer than the longest pause of `dial_loop`.
const GO_BACK_FOR: Duration = Duration::from_secs(2 * 60);
/// How many earlier addresses of someone we try at once.
const EARLIER_AT_ONCE: usize = 4;
/// How long to stay connected to someone to tell them that they were removed.
const TELL_WAIT: Duration = Duration::from_secs(20);
/// How long someone has to show that they know, before we ask again.
const TOLD_WAIT: Duration = Duration::from_secs(10);
/// How long each admin leaves the ones ranked above to make a repair first.
const REPAIR_TURN: Duration = Duration::from_secs(3);

/// What an app says about itself when it connects, each with a number that says what it is.
/// Whatever we do not know is skipped, so more can be added.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct About(Vec<(u8, Vec<u8>)>);

/// Goes up when apps should be able to tell that a friend's app is newer or older.
pub const APP_VERSION: u32 = 1;

impl About {
    const VERSION: u8 = 0;
    /// The time on their PC. See `Engine::compare_clocks`.
    const CLOCK: u8 = 1;

    fn us(clock: u64) -> Self {
        let version = APP_VERSION.to_le_bytes().to_vec();
        let clock = clock.to_le_bytes().to_vec();
        Self(vec![(Self::VERSION, version), (Self::CLOCK, clock)])
    }

    fn get<const N: usize>(&self, what: u8) -> Option<[u8; N]> {
        let (_, bytes) = self.0.iter().find(|(is, _)| *is == what)?;
        bytes.as_slice().try_into().ok()
    }

    fn version(&self) -> Option<u32> {
        self.get(Self::VERSION).map(u32::from_le_bytes)
    }

    fn clock(&self) -> Option<Clock> {
        let time = self.get(Self::CLOCK).map(u64::from_le_bytes)?;
        Some(Clock {
            time,
            at: Instant::now(),
        })
    }
}

/// What someone's clock said at one moment.
#[derive(Clone, Copy, Debug)]
struct Clock {
    time: u64,
    at: Instant,
}

impl Clock {
    /// What it says by now.
    fn now(&self) -> u64 {
        self.time.saturating_add(self.at.elapsed().as_secs())
    }
}

/// New kinds go at the end, and `FRAMES` counts them. Changing one needs a new `ALPN`.
#[derive(Serialize, Deserialize)]
enum Frame {
    /// From the dialler. `invite` is the fingerprint of an invite secret, never the secret.
    Hello {
        community: HeaderId,
        proof: ConnectionProof,
        invite: Option<[u8; 32]>,
        about: About,
    },
    /// From the listener, once it knows the dialler.
    Ready {
        proof: ConnectionProof,
        about: About,
    },
    /// From a new person, only after the inviter has proved who they are.
    Join {
        secret: InviteSecret,
        package: Vec<u8>,
    },
    HaveSteps(BTreeSet<HeaderId>),
    StepsDone,
    HavePosts(BTreeSet<PostId>),
    Item(Item),
    Stored(PostId),
    /// How new the address is that we have of each member.
    HaveAddresses(BTreeMap<MemberId, u64>),
    /// How new the name is that we have of each member.
    HaveNames(BTreeMap<MemberId, u64>),
    /// Who is leaving, and the hash of what they signed.
    HaveLeaves(BTreeMap<MemberId, [u8; 32]>),
    /// How new the picture is that we have of each member.
    HavePictures(BTreeMap<MemberId, u64>),
}

fn encode(frame: &Frame) -> Vec<u8> {
    postcard::to_allocvec(frame).expect("frames always encode")
}

const FRAMES: u8 = 12;
/// Where `Frame::Item` is in the list, and how many kinds of `Item` there are.
const ITEM: u8 = 6;
const ITEMS: u8 = 8;

/// Nothing if it is of a kind that only a newer version of the app knows.
fn decode_frame(bytes: &[u8]) -> Result<Option<Frame>, Error> {
    match bytes {
        [kind, ..] if *kind >= FRAMES => Ok(None),
        [ITEM, kind, ..] if *kind >= ITEMS => Ok(None),
        _ => decode(bytes).map(Some),
    }
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    match postcard::take_from_bytes(bytes) {
        Ok((value, [])) => Ok(value),
        _ => Err(Error::BadItem),
    }
}

/// Lets the fuzz tests reach the frame parser. Returns the frame encoded again, if it was valid.
#[doc(hidden)]
pub fn reencode(frame: &[u8]) -> Option<Vec<u8>> {
    decode::<Frame>(frame).ok().map(|f| encode(&f))
}

/// What a peer has asked for and not been given yet. Asking again replaces the earlier request, so
/// it does not cost us more.
#[derive(Default)]
struct Asked {
    steps: Option<BTreeSet<HeaderId>>,
    /// Which posts we have.
    list: bool,
    posts: Option<BTreeSet<PostId>>,
    addresses: Option<BTreeMap<MemberId, u64>>,
    names: Option<BTreeMap<MemberId, u64>>,
    leaves: Option<BTreeMap<MemberId, [u8; 32]>>,
    pictures: Option<BTreeMap<MemberId, u64>>,
}

/// How far we are in telling someone that they were removed. They answer each list of steps once they
/// have handled what we sent before it.
#[derive(Default)]
struct Telling {
    /// How often we sent our list of steps, and how often they answered.
    lists: usize,
    answers: usize,
    /// We gave them what they lacked when they connected.
    caught_up: bool,
    /// The answer that shows that they know, and when we asked for it.
    waiting_for: Option<(usize, Instant)>,
    /// How often they had answered by then.
    before: usize,
}

/// The sending side of one connection.
#[derive(Clone)]
struct Peer {
    member: MemberId,
    queue: mpsc::UnboundedSender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
    /// Something arrived out of order, so ask again for what we lack.
    behind: Arc<AtomicBool>,
    /// They have sent every step that we lacked when they connected.
    told_steps: Arc<AtomicBool>,
    /// They have said on this connection that they left.
    left: Arc<AtomicBool>,
    /// When they last did. Unlike `told_steps`, it stays when we lose the relay for a moment.
    compared: Arc<Mutex<Option<Instant>>>,
    asking: Arc<Mutex<Backoff>>,
    asked: Arc<Mutex<Asked>>,
    telling: Arc<Mutex<Telling>>,
    wake: Arc<Notify>,
    too_slow: Arc<Notify>,
    since: Instant,
    monitor: Option<Monitor>,
    /// Which version of the app they have.
    version: Option<u32>,
    clock: Option<Clock>,
}

impl Peer {
    fn new(member: MemberId, queue: mpsc::UnboundedSender<Vec<u8>>) -> Self {
        Self {
            member,
            queue,
            waiting: Arc::default(),
            behind: Arc::default(),
            told_steps: Arc::default(),
            left: Arc::default(),
            compared: Arc::default(),
            asking: Arc::new(Mutex::new(ASKING_AGAIN)),
            asked: Arc::default(),
            telling: Arc::default(),
            wake: Arc::default(),
            too_slow: Arc::default(),
            since: Instant::now(),
            monitor: None,
            version: None,
            clock: None,
        }
    }

    /// Ends the connection if there is no room, since the peer would otherwise miss something.
    fn send(&self, frame: &Frame) {
        self.send_bytes(encode(frame));
    }

    fn send_bytes(&self, bytes: Vec<u8>) {
        let more = |waiting: usize| Some(waiting + bytes.len()).filter(|total| *total <= MAX_QUEUE);
        let order = Ordering::Relaxed;
        match self.waiting.try_update(order, order, more) {
            // This only fails if the connection has already ended.
            Ok(_) => drop(self.queue.send(bytes)),
            Err(_) => self.too_slow.notify_one(),
        }
    }

    fn send_steps(&self, have: BTreeSet<HeaderId>) {
        lock(&self.telling).lists += 1;
        self.send(&Frame::HaveSteps(have));
    }

    fn refuse(&self, why: Refusal) {
        if let Some(monitor) = &self.monitor {
            monitor.refuse(why);
        }
    }

    async fn room(&self) {
        while self.waiting.load(Ordering::Relaxed) > ROOM {
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// Notes a request for `answer` to deal with.
    fn ask(&self, note: impl FnOnce(&mut Asked)) {
        note(&mut lock(&self.asked));
        self.wake.notify_one();
    }
}

struct Waiting {
    link: u64,
    fingerprint: [u8; 32],
    newcomer: Newcomer,
}

impl Waiting {
    /// Only their last request counts, or one connection could fill our memory with them.
    fn queue(self, joins: &mut Vec<Self>) {
        joins.retain(|w| w.newcomer.id != self.newcomer.id);
        joins.push(self);
    }
}

type Links = HashMap<u64, Peer>;

struct Inner {
    engine: Mutex<Engine>,
    /// The latest is last. The others are addresses we had before.
    nets: Mutex<Vec<Net>>,
    relays: Relays,
    links: Mutex<Links>,
    joins: Mutex<Vec<Waiting>>,
    events: broadcast::Sender<Event>,
    next: AtomicUsize,
    started: Instant,
    cannot_clean: AtomicBool,
    /// Those whose app connects in another way than ours, since we last tried.
    other_version: Mutex<BTreeSet<MemberId>>,
    heard_nobody: AtomicBool,
    /// When each person last told us what happened in the group, since we started.
    reached: Mutex<BTreeMap<MemberId, Instant>>,
    /// Since when the PC has been awake with this app open. See `CatchUp`.
    awake_since: Mutex<Option<Instant>>,
    #[cfg(test)]
    no_new_nets: AtomicBool,
}

/// Whom we have heard from, before a person changes the group. If two change it without knowing of each
/// other, it splits and has to be repaired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Company {
    /// Nobody knows something that we should have heard first, as far as we can tell.
    Enough,
    /// Of the owner and the admins, we have reached no other since we started or the PC slept.
    NoAdmin,
    /// We have not been connected to any other member for over a week, and they may never come back.
    NobodyForLong,
    /// We are not connected to any other member, or have not heard yet what they know.
    Nobody,
}

/// How many quarters of a second to wait before trying again whether anything can be saved.
const KEEP_AGAIN: u64 = 20;

/// How far the clocks of two PCs may be apart, in seconds, before we say so.
const CLOCKS_APART: u64 = 10 * 60;

/// Whose clock seems to be wrong. It only warns, and nothing is ever dated or deleted by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WrongClock {
    /// Several others have the same time, and we have another.
    Ours,
    /// We and these people have different times, and nobody else is there to say who is right.
    Someones(BTreeSet<MemberId>),
}

/// What to say about clocks, from what everyone we are connected to has. One that is wrong among many
/// gets its own warning, so the others say nothing.
fn compare(ours: u64, theirs: &BTreeMap<MemberId, u64>) -> Option<WrongClock> {
    let same = |a: u64, b: u64| a.abs_diff(b) <= CLOCKS_APART;
    let with = |time: u64| theirs.values().filter(|t| same(**t, time)).count();
    let apart: Vec<_> = theirs.values().filter(|t| !same(**t, ours)).collect();
    let agree = |time: u64| apart.iter().filter(|t| same(***t, time)).count();
    let most = apart.iter().map(|t| agree(**t)).max()?;
    // We count too, and so does whoever agrees with us.
    if most > 1 && most > with(ours) + 1 && 2 * most > theirs.len() {
        return Some(WrongClock::Ours);
    }
    (with(ours) == 0).then(|| WrongClock::Someones(theirs.keys().copied().collect()))
}

/// A running client. Dropping it stops everything.
pub struct Node {
    inner: Arc<Inner>,
    tasks: JoinSet<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// If something panicked while changing the engine, undoes what it had not saved first.
fn lock_engine(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|e| {
        let mut guard = e.into_inner();
        if guard.recover().is_ok() {
            engine.clear_poison();
        }
        guard
    })
}

impl Node {
    pub async fn start(mut engine: Engine, relays: Relays) -> Result<Self, Error> {
        let net = Net::start(engine.secret_to_answer_at()?, relays.clone()).await?;
        // A full disk must not stop us connecting. `chores` tries again and reports it.
        let clean = engine.expire().is_ok();
        engine.take_outbox();
        let inner = Arc::new(Inner {
            engine: Mutex::new(engine),
            nets: Mutex::new(vec![net.clone()]),
            relays,
            links: Mutex::default(),
            joins: Mutex::default(),
            events: broadcast::channel(1024).0,
            next: AtomicUsize::new(0),
            started: Instant::now(),
            cannot_clean: AtomicBool::new(false),
            other_version: Mutex::default(),
            heard_nobody: AtomicBool::new(false),
            reached: Mutex::default(),
            awake_since: Mutex::default(),
            #[cfg(test)]
            no_new_nets: AtomicBool::default(),
        });
        let mut tasks = JoinSet::new();
        tasks.spawn(keep_addresses(inner.clone(), net));
        tasks.spawn(tell_removed(inner.clone()));
        tasks.spawn(dial_loop(inner.clone()));
        tasks.spawn(chores(inner.clone(), clean));
        Ok(Self { inner, tasks })
    }

    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// Reads or changes the engine, then sends out anything new.
    pub fn with<T>(&self, work: impl FnOnce(&mut Engine) -> T) -> T {
        let result = work(&mut lock_engine(&self.inner.engine));
        self.inner.pump(None);
        result
    }

    /// Joins with an invite, and waits until we can chat.
    pub async fn join(&self, invite: &Invite) -> Result<(), Error> {
        let (thought_so, package) = self.with(|e| {
            let is_in = e.is_in();
            e.start_join(invite).map(|package| (is_in, package))
        })?;
        // They may think that they are in only because nobody could tell them otherwise. After the
        // inviter has said what happened, it is true. Only on this connection, where they have looked at
        // the invite first. There may be an older one.
        let told = Arc::new(AtomicBool::new(false));
        let is_told = || told.load(Ordering::Relaxed);
        let is_in = || (!thought_so || is_told()) && self.with(|e| e.is_in());
        let contact = Contact {
            member: invite.inviter,
            endpoint: invite.relay_only_endpoint,
            relay: invite.relay_url.clone(),
        };
        let link = self
            .inner
            .net()
            .connect(&contact.endpoint, &contact.relay)
            .await
            .map_err(|e| match e {
                tetherless_net::Error::Closed => Error::NoAnswer,
                tetherless_net::Error::OtherVersion => Error::OtherVersion,
                other => other.into(),
            })?;
        self.with(|e| e.save_contact(&contact))?;
        let monitor = link.monitor.clone();
        let join = Some(Joining {
            secret: invite.secret.clone(),
            package,
            told: told.clone(),
        });
        let run = dialled(self.inner.clone(), link, contact.member, join);
        tokio::pin!(run);
        let started = Instant::now();
        loop {
            tokio::select! {
                _ = &mut run => {
                    // The last thing it did may have been to let us in.
                    if is_in() {
                        return Ok(());
                    }
                    if self.with(|e| e.cannot_join_yet()) {
                        return Err(Error::NeedsUpdate);
                    }
                    return Err(match monitor.refusal() {
                        Some(Refusal::NeedsUpdate) => Error::NeedsUpdate,
                        Some(Refusal::BadInvite) => Error::Refused,
                        Some(Refusal::NotNow) => Error::NotAdmitted,
                        None => Error::NoAnswer,
                    });
                }
                () = sleep(Duration::from_millis(50)) => {}
            }
            if self.with(|e| e.cannot_join_yet()) {
                return Err(Error::NeedsUpdate);
            }
            // Someone who left changes their mind only if the invite works. The inviter would otherwise
            // have ended the connection before this.
            if is_told() {
                self.with(Engine::come_back)?;
            }
            if is_in() {
                // The connection ends here. The dial loop makes a normal one straight away.
                return Ok(());
            }
            if started.elapsed() > JOIN_WAIT {
                return Err(Error::NotAdmitted);
            }
        }
    }

    /// Whether a relay is connected to us right now. `Engine::is_online` stays true once it was.
    pub fn on_relay(&self) -> bool {
        self.inner.on_relay()
    }

    /// Whether `Event::CleanupFailed` still holds.
    pub fn cannot_clean(&self) -> bool {
        self.inner.cannot_clean.load(Ordering::Relaxed)
    }

    /// Members we cannot connect to until one of us has an update.
    pub fn cannot_connect(&self) -> BTreeSet<MemberId> {
        let mut found = lock(&self.inner.other_version).clone();
        found.retain(|id| !self.connected().contains(id));
        let engine = lock_engine(&self.inner.engine);
        found.retain(|id| engine.is_member(*id));
        found
    }

    /// Whether nobody in the group has answered for so long that we may have been removed.
    pub fn heard_nobody(&self) -> bool {
        self.inner.heard_nobody.load(Ordering::Relaxed)
    }

    /// Whom we have heard from, before a person changes the group. Someone who is not a member yet does
    /// not count.
    pub fn company(&self) -> Company {
        let awake = *lock(&self.inner.awake_since);
        // While the PC slept, the group may have changed, and connections from before may be dead.
        let fresh = |at: Instant| awake.is_none_or(|since| at >= since);
        let mut compared = BTreeSet::new();
        // Every connection goes through a relay for now, so without one they are all gone.
        if self.on_relay() {
            let links = lock(&self.inner.links);
            let told = links.values();
            let told = told.filter(|p| lock(&p.compared).is_some_and(fresh));
            compared.extend(told.map(|p| p.member));
        }
        let mut reached = lock(&self.inner.reached).clone();
        reached.retain(|_, at| fresh(*at));
        let reached = reached.into_keys().collect();
        let long = self.heard_nobody();
        company(&lock_engine(&self.inner.engine), &compared, &reached, long)
    }

    /// Whose clock seems to be wrong, going by everyone we are connected to.
    pub fn wrong_clock(&self) -> Option<WrongClock> {
        let awake = *lock(&self.inner.awake_since);
        let engine = lock_engine(&self.inner.engine);
        // What someone said before this PC slept may be off by as long as that took.
        let clocks = clocks(&engine, &lock(&self.inner.links), awake);
        compare(engine.now(), &clocks)
    }

    pub fn connected(&self) -> BTreeSet<MemberId> {
        lock(&self.inner.links).values().map(|p| p.member).collect()
    }

    /// Which version of the app each connected member has, if they said.
    pub fn versions(&self) -> HashMap<MemberId, u32> {
        let links = lock(&self.inner.links);
        let known = links.values().filter_map(|p| Some((p.member, p.version?)));
        known.collect()
    }

    /// Sends a message. The time it takes to be confirmed counts from now, even if the engine is
    /// busy with something else first.
    pub fn send_to(&self, channel: ChannelId, text: &str) -> Result<(), Error> {
        self.answer(channel, text, None)
    }

    /// Answers a message in the same channel, by its number.
    pub fn answer(&self, channel: ChannelId, text: &str, to: Option<i64>) -> Result<(), Error> {
        let started = Instant::now();
        self.with(|e| e.answer(channel, text, to, started))
    }

    /// Sends to the first channel.
    pub fn send(&self, text: &str) -> Result<(), Error> {
        self.send_to(ChannelId::GENERAL, text)
    }

    pub fn stats(&self) -> Stats {
        let messages = lock_engine(&self.inner.engine).confirmations();
        let links = lock(&self.inner.links);
        let mut links: Vec<_> = links.iter().collect();
        // If there are several to one person, the newest is the one that lasts.
        links.sort_by_key(|(id, _)| **id);
        let quality = |p: &Peer| p.monitor.as_ref().and_then(Monitor::quality);
        Stats {
            messages,
            connections: links.iter().map(|(_, p)| (p.member, quality(p))).collect(),
        }
    }

    pub async fn stop(mut self) {
        self.tasks.abort_all();
        let nets = std::mem::take(&mut *lock(&self.inner.nets));
        let mut closing = JoinSet::new();
        for net in nets {
            closing.spawn(async move { net.close().await });
        }
        closing.join_all().await;
        while self.tasks.join_next().await.is_some() {}
        // Tasks those had started may take a moment longer. The profile stays locked until then.
        let finished = async {
            while Arc::strong_count(&self.inner) > 1 {
                sleep(Duration::from_millis(5)).await;
            }
        };
        let _ = timeout(Duration::from_secs(5), finished).await;
    }
}

impl Inner {
    /// Our latest address. Everything we start ourselves comes from there.
    fn net(&self) -> Net {
        let nets = lock(&self.nets);
        nets.last().expect("there is always one").clone()
    }

    async fn start_net(&self, secret: [u8; 32]) -> Result<Net, tetherless_net::Error> {
        #[cfg(test)]
        if self.no_new_nets.load(Ordering::Relaxed) {
            return Err(tetherless_net::Error::Bind);
        }
        Net::start(secret, self.relays.clone()).await
    }

    /// Whether a relay is connected to any of our addresses. After a removal, the latest one takes a
    /// moment to connect, and until then the one before it still works.
    fn on_relay(&self) -> bool {
        lock(&self.nets).iter().any(Net::on_relay)
    }

    /// Sends new items to every connected peer who may have them. `from` is an item that has just
    /// arrived, and the connection it came from.
    fn pump(&self, from: Option<(u64, &Item)>) {
        let mut engine = lock_engine(&self.engine);
        send_new(&mut engine, &lock(&self.links), from);
        for event in engine.take_events() {
            if matches!(event, Event::Deleted) {
                // We have nothing to do with these people any more.
                lock(&self.links).clear();
            }
            // Nobody listening is fine. Everything is in the database.
            let _ = self.events.send(event);
        }
        if engine.stopped().is_some() {
            // Another copy of us has to do with them now.
            lock(&self.links).clear();
        }
    }

    fn channel_hello(&self, link: &Link, invite: Option<[u8; 32]>) -> Result<Frame, Error> {
        let engine = lock_engine(&self.engine);
        if engine.stopped().is_some() {
            return Err(Error::Stopped);
        }
        Ok(Frame::Hello {
            community: engine.community().ok_or(Error::NotMember)?,
            proof: engine
                .identity()
                .prove_connection(Side::Dialler, &link.channel)?,
            invite,
            about: About::us(engine.now()),
        })
    }

    /// Decides whether to talk to an incoming peer, before revealing who we are.
    fn check_hello(&self, link: &Link, hello: Frame) -> Result<(Greeted, Frame), Error> {
        let Frame::Hello {
            community,
            proof,
            invite,
            about,
        } = hello
        else {
            return Err(Error::BadItem);
        };
        let engine = lock_engine(&self.engine);
        if engine.stopped().is_some() {
            return Err(Error::Stopped);
        }
        let member = engine
            .verifier()
            .check_connection(&proof, Side::Dialler, &link.channel)?;
        let invited = match invite {
            Some(fingerprint) => engine.invite_is_valid(&fingerprint)?,
            None => false,
        };
        let known = engine.was_ever_member(member);
        if engine.community() != Some(community) || !(known || invited) {
            return Err(Error::NotMember);
        }
        let proof = engine
            .identity()
            .prove_connection(Side::Listener, &link.channel)?;
        let ready = Frame::Ready {
            proof,
            about: About::us(engine.now()),
        };
        let greeted = Greeted {
            member,
            invited,
            version: about.version(),
            clock: about.clock(),
            told: Arc::default(),
        };
        Ok((greeted, ready))
    }
}

/// Who is at the other end.
struct Greeted {
    member: MemberId,
    /// They have an invite of ours that works.
    invited: bool,
    version: Option<u32>,
    clock: Option<Clock>,
    /// See `Peer::told_steps`.
    told: Arc<AtomicBool>,
}

/// Only the item that arrived is left out for whoever sent it. There may be others waiting, such as
/// our answer to it or something we wrote at the same moment.
fn send_new(engine: &mut Engine, links: &HashMap<u64, Peer>, from: Option<(u64, &Item)>) {
    for item in engine.take_outbox() {
        for (id, peer) in links {
            if from != Some((*id, &item)) && engine.may_send(peer.member, &item) {
                peer.send(&Frame::Item(item.clone()));
            }
        }
    }
}

/// An address of ours that answers.
struct Listening {
    secret: [u8; 32],
    net: Net,
    /// It stays at least until then.
    until: Instant,
    /// It is our latest address, or was. We only go back to the others for a moment.
    was_latest: bool,
    _tasks: JoinSet<()>,
}

impl Listening {
    fn new(inner: &Arc<Inner>, secret: [u8; 32], net: Net) -> Self {
        let mut tasks = JoinSet::new();
        tasks.spawn(accept_loop(inner.clone(), net.clone()));
        tasks.spawn(share_address(inner.clone(), net.clone()));
        Self {
            secret,
            net,
            until: Instant::now(),
            was_latest: false,
            _tasks: tasks,
        }
    }

    /// Whether it still has to answer. `works` is whether nothing has to answer instead of our latest
    /// address.
    fn stays(&self, now: Instant, works: bool) -> bool {
        let instead = !works && self.was_latest && self.net.on_relay();
        self.until > now || instead && self.until + NEW_ADDRESS_WAIT > now
    }
}

/// Moves to a new address when the engine has one, and answers at old ones for as long as needed.
async fn keep_addresses(inner: Arc<Inner>, net: Net) {
    let mut tick = interval(Duration::from_millis(250));
    let mut closing = JoinSet::new();
    let mut retry = Instant::now();
    let first = lock_engine(&inner.engine).secret_to_answer_at();
    let mut listening: Vec<Listening> = Vec::new();
    let mut go_back = None;
    // The engine may have moved on already.
    match first {
        Ok(secret) if tetherless_net::endpoint_id(&secret) == net.id() => {
            listening.push(Listening::new(&inner, secret, net));
        }
        _ => {
            closing.spawn(async move { net.close().await });
        }
    }
    loop {
        tick.tick().await;
        while closing.try_join_next().is_some() {}
        let (current, old, back, stopped) = {
            let mut engine = lock_engine(&inner.engine);
            let current = engine.secret_to_answer_at();
            let (Ok(current), Ok(old)) = (current, engine.old_endpoint_secret()) else {
                continue;
            };
            let back = engine.time_to_go_back().ok().flatten();
            (current, old, back, engine.stopped().is_some())
        };
        // Kept until it works, since it comes only once in a while.
        go_back = back.or(go_back).filter(|_| !stopped);
        let now = Instant::now();
        // The PC that they moved to may go back to an address from before as well.
        if stopped {
            for listening in &mut listening {
                listening.until = listening.until.min(now + OLD_ADDRESS_WAIT);
            }
        }
        for (secret, stay) in [
            (old, OLD_ADDRESS_WAIT),
            (Some(current), OLD_ADDRESS_WAIT),
            (go_back, GO_BACK_FOR),
        ] {
            let Some(secret) = secret else { continue };
            if let Some(is) = listening.iter_mut().find(|l| l.secret == secret) {
                is.until = is.until.max(now + stay);
                continue;
            }
            if now < retry {
                continue;
            }
            match inner.start_net(secret).await {
                Ok(net) => {
                    let mut new = Listening::new(&inner, secret, net);
                    new.until = now + stay;
                    listening.push(new);
                }
                Err(_) => retry = now + Duration::from_secs(5),
            }
        }
        if go_back.is_some_and(|b| listening.iter().any(|l| l.secret == b)) {
            go_back = None;
        }
        listening.sort_by_key(|l| l.secret == current);
        // Once we have moved to another PC, that one answers at the address before.
        let mut works = stopped;
        match listening.last_mut().filter(|l| l.secret == current) {
            Some(latest) => {
                latest.was_latest = true;
                works |= latest.net.on_relay();
            }
            // Until the new one works, the one before it is better than none.
            None if !stopped => continue,
            None => {}
        }
        let (keep, end) = listening.into_iter().partition(|l| l.stays(now, works));
        listening = keep;
        // If none is left, the last one stays here, closed. There is nothing to do with it.
        if !listening.is_empty() {
            *lock(&inner.nets) = listening.iter().map(|l| l.net.clone()).collect();
        }
        for Listening { net, .. } in end {
            closing.spawn(async move { net.close().await });
        }
    }
}

/// Tells members where to reach us, once we have a relay and whenever it changes.
async fn share_address(inner: Arc<Inner>, net: Net) {
    let mut known: Option<String> = None;
    loop {
        let (endpoint, relay) = net.address(known.as_deref()).await;
        let address = (endpoint, relay);
        {
            let mut engine = lock_engine(&inner.engine);
            let latest = engine.endpoint_secret();
            let latest = latest.is_ok_and(|s| tetherless_net::endpoint_id(&s) == endpoint);
            // Moving to a new address has told everyone already, if the relay is the same.
            if latest && engine.address() != Some(&address) {
                // If this fails, the address is still kept for invites, and is shared at the next
                // start.
                let _ = engine.set_address(endpoint, address.1.clone());
            }
        }
        inner.pump(None);
        known = Some(address.1);
    }
}

/// Tells people whom we removed that they are out. They no longer know where any of us are.
async fn tell_removed(inner: Arc<Inner>) {
    let mut tick = interval(Duration::from_secs(1));
    loop {
        tick.tick().await;
        let next = {
            let mut engine = lock_engine(&inner.engine);
            for peer in lock(&inner.links).values() {
                let _ = check_told(&mut engine, peer);
            }
            engine.next_to_tell()
        };
        let Ok(Some(addresses)) = next else {
            continue;
        };
        let member = addresses[0].member;
        let connected = lock(&inner.links).values().any(|p| p.member == member);
        if connected {
            continue;
        }
        // Whoever connects shows their address, so this one is used once and thrown away.
        let knock = async {
            let net = Net::start(random_secret()?, inner.relays.clone()).await?;
            let work = async {
                let Ok(link) = connect_any(&net, &addresses).await else {
                    return Ok(());
                };
                lock_engine(&inner.engine).reached(member)?;
                let link = dialled(inner.clone(), link, member, None);
                let told = async {
                    let is_told = || {
                        let mut engine = lock_engine(&inner.engine);
                        for peer in lock(&inner.links).values() {
                            let _ = check_told(&mut engine, peer);
                        }
                        !engine.is_to_be_told(member).unwrap_or(false)
                    };
                    while !is_told() {
                        sleep(Duration::from_millis(250)).await;
                    }
                };
                tokio::select! {
                    () = link => {}
                    () = told => {}
                    () = sleep(TELL_WAIT) => {}
                }
                Ok::<_, Error>(())
            };
            let result = work.await;
            net.close().await;
            result
        };
        // If they are not there, it tries again later.
        let _ = knock.await;
    }
}

/// Notes whether someone we removed knows it by now, and otherwise asks them something that they answer
/// after hearing of it.
fn check_told(engine: &mut Engine, peer: &Peer) -> Result<(), Error> {
    if !engine.is_to_be_told(peer.member)? || engine.has_outbox() {
        return Ok(());
    }
    let mut telling = lock(&peer.telling);
    match telling.waiting_for {
        Some((answer, _)) if telling.answers >= answer => {
            drop(telling);
            engine.was_told(peer.member)
        }
        Some((_, since)) if since.elapsed() < TOLD_WAIT => Ok(()),
        // They answer only once if two of our lists reach them at about the same time.
        Some(_) if telling.answers > telling.before => {
            drop(telling);
            engine.was_told(peer.member)
        }
        _ if !telling.caught_up => Ok(()),
        _ => {
            telling.before = telling.answers;
            telling.waiting_for = Some((telling.lists + 1, Instant::now()));
            drop(telling);
            peer.send_steps(engine.step_ids_for(peer.member)?);
            Ok(())
        }
    }
}

fn random_secret() -> Result<[u8; 32], Error> {
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).map_err(|_| Error::Random)?;
    Ok(secret)
}

async fn accept_loop(inner: Arc<Inner>, net: Net) {
    let limit = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    let mut running = JoinSet::new();
    while let Some(incoming) = net.accept().await {
        while running.try_join_next().is_some() {}
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let inner = inner.clone();
        running.spawn(async move {
            let greeting = async {
                let mut link = incoming.finish().await?;
                let hello = decode(&link.reader.read(MAX_HELLO).await?)?;
                let known = inner.check_hello(&link, hello);
                match &known {
                    Err(Error::NotMember) => link.monitor.refuse(Refusal::BadInvite),
                    Err(e) if e.is_storage() => link.monitor.refuse(Refusal::NotNow),
                    _ => {}
                }
                let (who, ready) = known?;
                link.writer.write(&encode(&ready)).await?;
                Ok::<_, Error>((link, who))
            };
            let greeted = timeout(HANDSHAKE_WAIT, greeting).await;
            drop(permit);
            if let Ok(Ok((link, who))) = greeted {
                run_link(inner, link, who).await;
            }
        });
    }
}

/// What someone who uses an invite sends first.
struct Joining {
    secret: InviteSecret,
    package: Vec<u8>,
    /// Set once the inviter has accepted it, and sent every step that we lacked.
    told: Arc<AtomicBool>,
}

/// Greets a peer we dialled, checks they are who we expected, then exchanges items.
async fn dialled(inner: Arc<Inner>, mut link: Link, expected: MemberId, join: Option<Joining>) {
    let told = join.as_ref().map(|j| j.told.clone()).unwrap_or_default();
    let greeting = async {
        let hello = inner.channel_hello(&link, join.as_ref().map(|j| j.secret.fingerprint()))?;
        link.writer.write(&encode(&hello)).await?;
        let Frame::Ready { proof, about } = decode(&link.reader.read(MAX_HELLO).await?)? else {
            return Err(Error::BadItem);
        };
        let member = lock_engine(&inner.engine).verifier().check_connection(
            &proof,
            Side::Listener,
            &link.channel,
        )?;
        if member != expected {
            return Err(Error::BadItem);
        }
        if let Some(Joining {
            secret, package, ..
        }) = join
        {
            // So that they know whether a used invite is a second try, or a person who left.
            let left = lock_engine(&inner.engine).our_leave();
            if let Some(left) = left {
                link.writer.write(&encode(&Frame::Item(left))).await?;
            }
            link.writer
                .write(&encode(&Frame::Join { secret, package }))
                .await?;
        }
        Ok((about.version(), about.clock()))
    };
    if let Ok(Ok((version, clock))) = timeout(HANDSHAKE_WAIT, greeting).await {
        let who = Greeted {
            member: expected,
            invited: false,
            version,
            clock,
            told,
        };
        run_link(inner, link, who).await;
    }
}

/// Removes the peer from the list however its connection ends.
struct Registered {
    inner: Arc<Inner>,
    id: u64,
}

impl Drop for Registered {
    fn drop(&mut self) {
        lock(&self.inner.links).remove(&self.id);
    }
}

/// Ends a member's oldest connection if they have too many.
fn add_link(links: &mut HashMap<u64, Peer>, id: u64, peer: Peer) {
    let same = links.iter().filter(|(_, p)| p.member == peer.member);
    let mut same: Vec<u64> = same.map(|(id, _)| *id).collect();
    same.sort_unstable();
    let extra = (same.len() + 1).saturating_sub(MAX_LINKS_EACH);
    for old in &same[..extra] {
        links.remove(old);
    }
    links.insert(id, peer);
}

async fn run_link(inner: Arc<Inner>, link: Link, who: Greeted) {
    let Greeted {
        member,
        invited,
        version,
        clock,
        told,
    } = who;
    let (queue, outgoing) = mpsc::unbounded_channel();
    let peer = Peer {
        monitor: Some(link.monitor),
        version,
        clock,
        told_steps: told,
        ..Peer::new(member, queue)
    };
    let id = inner.next.fetch_add(1, Ordering::Relaxed) as u64;
    {
        // This copy may have stopped while we said hello.
        let engine = lock_engine(&inner.engine);
        if engine.stopped().is_some() {
            return;
        }
        add_link(&mut lock(&inner.links), id, peer.clone());
    }
    let _registered = Registered {
        inner: inner.clone(),
        id,
    };

    let waiting = peer.waiting.clone();
    let have = lock_engine(&inner.engine).step_ids_for(member);
    if let Ok(have) = have {
        peer.send_steps(have);
    }
    tokio::select! {
        _ = write_all(link.writer, outgoing, waiting) => {}
        _ = read_all(&inner, link.reader, &peer, id, invited) => {}
        _ = answer(&inner.engine, &peer) => {}
        () = until_dropped(&inner.links, id, &peer) => {}
    }
}

/// Waits until the peer is too slow, or its connection was taken off the list.
async fn until_dropped(links: &Mutex<HashMap<u64, Peer>>, id: u64, peer: &Peer) {
    while lock(links).contains_key(&id) {
        if timeout(Duration::from_secs(1), peer.too_slow.notified())
            .await
            .is_ok()
        {
            return;
        }
    }
}

async fn write_all(
    mut writer: Writer,
    mut outgoing: mpsc::UnboundedReceiver<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
) -> Result<(), Error> {
    while let Some(frame) = outgoing.recv().await {
        writer.write(&frame).await?;
        waiting.fetch_sub(frame.len(), Ordering::Relaxed);
    }
    Ok(())
}

/// Sends a peer what it asked for, a little at a time.
async fn answer(engine: &Mutex<Engine>, peer: &Peer) -> Result<(), Error> {
    let mut quick = 0;
    loop {
        let Asked {
            steps,
            list,
            posts,
            addresses,
            names,
            leaves,
            pictures,
        } = std::mem::take(&mut *lock(&peer.asked));
        let nothing = steps.is_none()
            && !list
            && posts.is_none()
            && addresses.is_none()
            && names.is_none()
            && leaves.is_none()
            && pictures.is_none();
        if nothing {
            peer.wake.notified().await;
            continue;
        }
        let mut sent = false;
        if let Some(have) = steps {
            let missing = lock_engine(engine).missing_steps_for(peer.member, &have)?;
            for id in missing {
                peer.room().await;
                let engine = lock_engine(engine);
                if let Some(item) = engine.step(id)?
                    && engine.may_send(peer.member, &item)
                {
                    sent = true;
                    peer.send(&Frame::Item(item));
                }
            }
            peer.send(&Frame::StepsDone);
            lock(&peer.telling).caught_up = true;
        }
        if list {
            peer.room().await;
            let engine = lock_engine(engine);
            // A removed member must not learn even how many messages there are.
            if engine.may_post(peer.member) {
                peer.send(&Frame::HavePosts(engine.post_ids()?));
            }
            if engine.shares_with(peer.member) {
                peer.send(&Frame::HaveAddresses(engine.address_dates()?));
                peer.send(&Frame::HaveNames(engine.name_dates()?));
                peer.send(&Frame::HavePictures(engine.picture_dates()?));
            }
            if engine.hears_of_leaving(peer.member) {
                peer.send(&Frame::HaveLeaves(engine.leaves()));
            }
        }
        if let Some(have) = leaves {
            let engine = lock_engine(engine);
            for item in engine.leaves_missing_from(&have) {
                if engine.may_send(peer.member, &item) {
                    peer.send(&Frame::Item(item));
                }
            }
        }
        if let Some(have) = addresses {
            let engine = lock_engine(engine);
            for item in engine.addresses_missing_from(&have)? {
                if engine.may_send(peer.member, &item) {
                    peer.send(&Frame::Item(item));
                }
            }
        }
        if let Some(have) = names {
            let engine = lock_engine(engine);
            for item in engine.names_missing_from(&have)? {
                if engine.may_send(peer.member, &item) {
                    peer.send(&Frame::Item(item));
                }
            }
        }
        if let Some(have) = pictures {
            let missing = lock_engine(engine).pictures_missing_from(&have)?;
            for member in missing {
                peer.room().await;
                let engine = lock_engine(engine);
                if let Some(item) = engine.signed_picture(member)?
                    && engine.may_send(peer.member, &item)
                {
                    // They are large, so someone who keeps asking has to wait each time.
                    sent = true;
                    peer.send(&Frame::Item(item));
                }
            }
        }
        if let Some(have) = posts {
            let (missing, requests) = {
                let engine = lock_engine(engine);
                // Reading every post for someone who may have none would be wasted work.
                if engine.is_member(peer.member) {
                    let mut missing = engine.missing_posts(&have)?;
                    let mut again = engine.unconfirmed_posts()?;
                    again.retain(|id| have.contains(id));
                    missing.extend(again);
                    (missing, engine.rejoin_requests())
                } else {
                    Default::default()
                }
            };
            for id in missing {
                peer.room().await;
                let engine = lock_engine(engine);
                if let Some(item) = engine.carried(id)?
                    && engine.may_send(peer.member, &item)
                {
                    sent = true;
                    peer.send(&Frame::Item(item));
                }
            }
            let engine = lock_engine(engine);
            for item in requests {
                if engine.may_send(peer.member, &item) {
                    peer.send(&Frame::Item(item));
                }
            }
        }
        quick += 1;
        if sent || quick == QUICK_ANSWERS {
            quick = 0;
            sleep(ANSWER_PAUSE).await;
        }
    }
}

async fn read_all(
    inner: &Inner,
    mut reader: Reader,
    peer: &Peer,
    link: u64,
    invited: bool,
) -> Result<(), Error> {
    loop {
        let Some(frame) = decode_frame(&reader.read(MAX_FRAME).await?)? else {
            continue;
        };
        match frame {
            // We let them in, but the connection ended before they knew. Everything we have includes
            // what lets them in.
            Frame::Join { secret, .. } if lock_engine(&inner.engine).is_member(peer.member) => {
                let used = {
                    let mut engine = lock_engine(&inner.engine);
                    let mark = secret.fingerprint();
                    let works = engine.invite_is_valid(&mark);
                    works.and_then(|works| {
                        // Someone who left needs one that works, like anyone else.
                        if !works && peer.left.load(Ordering::Relaxed) {
                            return Err(Error::BadInvite);
                        }
                        // It may be a new one, and nobody else may use it after them.
                        engine.cancel_invite(&mark)?;
                        if works {
                            engine.expect_back(peer.member);
                        }
                        Ok(())
                    })
                };
                match &used {
                    Ok(()) => {}
                    Err(Error::BadInvite) => peer.refuse(Refusal::BadInvite),
                    Err(_) => peer.refuse(Refusal::NotNow),
                }
                used?;
                peer.ask(|a| a.steps = Some(BTreeSet::new()));
            }
            Frame::Join { secret, package } => {
                let checked = match invited {
                    true => lock_engine(&inner.engine).check_join(peer.member, &secret, &package),
                    // It was used or cancelled, and we answered because they were a member once.
                    false => Err(Error::BadInvite),
                };
                match &checked {
                    Ok(_) => {}
                    Err(Error::BadInvite) => peer.refuse(Refusal::BadInvite),
                    Err(_) => peer.refuse(Refusal::NotNow),
                }
                let (fingerprint, newcomer) = checked?;
                let waiting = Waiting {
                    link,
                    fingerprint,
                    newcomer,
                };
                waiting.queue(&mut lock(&inner.joins));
            }
            Frame::HaveSteps(have) => peer.ask(|a| a.steps = Some(have)),
            Frame::StepsDone => {
                peer.told_steps.store(true, Ordering::Relaxed);
                let now = Instant::now();
                *lock(&peer.compared) = Some(now);
                lock(&inner.reached).insert(peer.member, now);
                lock(&peer.telling).answers += 1;
                peer.ask(|a| a.list = true);
            }
            Frame::HavePosts(have) => peer.ask(|a| a.posts = Some(have)),
            Frame::HaveAddresses(have) => {
                let mut engine = lock_engine(&inner.engine);
                if engine.is_member(peer.member) {
                    let ours = engine.address_date()?;
                    if ours.is_some() && have.get(&engine.me()).copied() == ours {
                        engine.knows_our_address(peer.member)?;
                    }
                    peer.ask(|a| a.addresses = Some(have));
                }
            }
            Frame::HaveNames(have) => {
                if lock_engine(&inner.engine).is_member(peer.member) {
                    peer.ask(|a| a.names = Some(have));
                }
            }
            Frame::HaveLeaves(have) => {
                let mut engine = lock_engine(&inner.engine);
                if engine.hears_of_leaving(peer.member) {
                    if have.contains_key(&engine.me()) && !engine.has_left() {
                        send_own_request(&engine, peer);
                    }
                    engine.others_have_leaves(&have)?;
                    peer.ask(|a| a.leaves = Some(have));
                }
                drop(engine);
                inner.pump(None);
            }
            Frame::HavePictures(have) => {
                if lock_engine(&inner.engine).is_member(peer.member) {
                    peer.ask(|a| a.pictures = Some(have));
                }
            }
            Frame::Item(Item::Post { .. }) if !lock_engine(&inner.engine).may_post(peer.member) => {
            }
            Frame::Item(item) => {
                let result = lock_engine(&inner.engine).receive(item.clone());
                inner.pump(Some((link, &item)));
                if let Item::Leave(leave) = &item {
                    let engine = lock_engine(&inner.engine);
                    if leave.member() == peer.member {
                        peer.left.store(true, Ordering::Relaxed);
                    }
                    if leave.member() == engine.me() && !engine.has_left() {
                        send_own_request(&engine, peer);
                    }
                    // So that whoever leaves knows that we have it. If it does not count, an answer would
                    // make them send it again, for ever.
                    if engine.has_leave(leave) && engine.hears_of_leaving(peer.member) {
                        peer.send(&Frame::HaveLeaves(engine.leaves()));
                    }
                }
                match result {
                    Ok(Some(id)) => peer.send(&Frame::Stored(id)),
                    Ok(None) => {}
                    Err(Error::OutOfOrder) => peer.behind.store(true, Ordering::Relaxed),
                    // Neither is their fault, and what else they send may be fine.
                    Err(Error::Full | Error::TooLarge | Error::NeedsUpdate) => {}
                    Err(e) => return Err(e),
                }
            }
            Frame::Stored(id) => {
                stored(&inner.engine, peer, id, || inner.pump(None))?;
            }
            Frame::Hello { .. } | Frame::Ready { .. } => return Err(Error::BadItem),
        }
    }
}

/// They still think that we are leaving. This says that we changed our mind. They send us no list of
/// posts until they know, which is what usually makes us send it.
fn send_own_request(engine: &Engine, peer: &Peer) {
    let own = engine.rejoin_requests().into_iter();
    for item in own.filter(
        |item| matches!(item, Item::Rejoin(r) | Item::Move(r, _) if r.member() == engine.me()),
    ) {
        if engine.may_send(peer.member, &item) {
            peer.send(&Frame::Item(item));
        }
    }
}

/// Someone says they stored one of our posts. Anyone who was ever a member can say so any number of
/// times, so `pump` only runs if that changed something.
fn stored(
    engine: &Mutex<Engine>,
    peer: &Peer,
    id: PostId,
    pump: impl FnOnce(),
) -> Result<(), Error> {
    let now = Instant::now();
    let mut engine = lock_engine(engine);
    let is_member = engine.is_member(peer.member);
    if is_member && engine.is_our_address(id) {
        engine.knows_our_address(peer.member)?;
    }
    let changed = is_member && engine.confirm(id, now, peer.since)?;
    drop(engine);
    if changed {
        pump();
    }
    Ok(())
}

/// Connects to whichever of someone's addresses answers first. If none of them do, says whether that
/// is because their app is another version.
async fn connect_any(net: &Net, addresses: &[Contact]) -> Result<Link, tetherless_net::Error> {
    let mut calls = JoinSet::new();
    for at in addresses {
        let (net, at) = (net.clone(), at.clone());
        calls.spawn(async move { net.connect(&at.endpoint, &at.relay).await });
    }
    let mut why = tetherless_net::Error::Closed;
    while let Some(call) = calls.join_next().await {
        match call {
            Ok(Ok(link)) => return Ok(link),
            Ok(Err(e @ tetherless_net::Error::OtherVersion)) => why = e,
            _ => {}
        }
    }
    Err(why)
}

/// Keeps trying to reach every member we are not connected to.
async fn dial_loop(inner: Arc<Inner>) {
    let mut retry: HashMap<MemberId, (Instant, Duration, usize)> = HashMap::new();
    let mut running = JoinSet::new();
    let dialling: Arc<Mutex<BTreeSet<MemberId>>> = Arc::default();
    let mut tick = interval(Duration::from_millis(500));
    loop {
        tick.tick().await;
        while running.try_join_next().is_some() {}
        // Before asking whom to call. The other way around, someone who is removed in between would be
        // called from our next address.
        let net = inner.net();
        // A person still joining talks only to their inviter, inside `Node::join`.
        let contacts = lock_engine(&inner.engine).to_dial().unwrap_or_default();
        let connected: BTreeSet<_> = lock(&inner.links).values().map(|p| p.member).collect();
        for mut addresses in contacts {
            let member = addresses[0].member;
            if connected.contains(&member) || lock(&dialling).contains(&member) {
                continue;
            }
            let (next, wait, tries) =
                retry
                    .entry(member)
                    .or_insert((Instant::now(), Duration::from_secs(1), 0));
            if Instant::now() < *next {
                continue;
            }
            *next = Instant::now() + *wait;
            *wait = (*wait * 2).min(Duration::from_secs(60));
            // An earlier one works if they went back to an old copy of their profile, or cannot find us
            // either. We try those in turn, soon enough for the short time that they answer there.
            let earlier = addresses.split_off(1);
            let mut groups = earlier.chunks(EARLIER_AT_ONCE);
            let turn = *tries % groups.len().max(1);
            addresses.extend(groups.nth(turn).into_iter().flatten().cloned());
            *tries += 1;
            lock(&dialling).insert(member);
            let (inner, net, dialling) = (inner.clone(), net.clone(), dialling.clone());
            running.spawn(async move {
                let link = connect_any(&net, &addresses).await;
                lock(&dialling).remove(&member);
                match link {
                    Ok(link) => {
                        lock(&inner.other_version).remove(&member);
                        dialled(inner, link, member, None).await;
                    }
                    Err(tetherless_net::Error::OtherVersion) => {
                        let mut engine = lock_engine(&inner.engine);
                        if engine.is_member(member) {
                            // They are there, and did not turn us away.
                            let _ = engine.heard_someone();
                        }
                        drop(engine);
                        if lock(&inner.other_version).insert(member) {
                            let _ = inner.events.send(Event::CannotConnect(member));
                        }
                    }
                    // They may be offline, which says nothing about their version.
                    Err(_) => {}
                }
            });
        }
        // Someone who was reachable gets a quick retry if they drop off.
        for member in connected {
            retry.remove(&member);
            lock(&inner.other_version).remove(&member);
        }
    }
}

/// Whoever was removed while this app was closed may still have an invite from it. So before letting
/// anyone in, it hears from every member what happened, or gives them time to connect. One of them is
/// not enough, since that could be the person who was removed.
#[derive(Default)]
struct CatchUp {
    /// Since when we have been on a relay without a break.
    online_since: Option<Instant>,
    /// Since when the PC has been awake with this app open.
    awake_since: Option<Instant>,
    looked: Option<Instant>,
    /// Since when we have known that we are out of the group that we left.
    out_since: Option<Instant>,
}

impl CatchUp {
    fn is_done(&mut self, now: Instant, on_relay: bool, engine: &Engine, links: &Links) -> bool {
        let slept = self.looked.replace(now);
        let slept = slept.is_some_and(|before| now.duration_since(before) > SLEPT);
        if slept {
            self.awake_since = None;
        }
        self.awake_since.get_or_insert(now);
        if slept || !on_relay {
            // What we heard is old, and connections from before may still be listed.
            self.online_since = None;
            for peer in links.values() {
                peer.told_steps.store(false, Ordering::Relaxed);
            }
        }
        let told = Self::told(links);
        let me = engine.me();
        let all = engine.roster().is_some_and(|r| {
            let mut others = r.members().iter().filter(|m| **m != me);
            others.all(|m| told.contains(m))
        });
        on_relay && {
            let since = *self.online_since.get_or_insert(now);
            all || now.duration_since(since) >= CATCH_UP_WAIT
        }
    }

    /// Who told us what happened since we were last asleep or offline.
    fn told(links: &Links) -> BTreeSet<MemberId> {
        let told = links.values();
        let told = told.filter(|p| p.told_steps.load(Ordering::Relaxed));
        told.map(|p| p.member).collect()
    }

    /// Whether someone who was removed has now heard from anyone in the group, for
    /// `Engine::delete_when_due`. Someone with a deleted channel has to hear from the owner or an
    /// admin, since others may not know either that it was brought back. Nothing while that may
    /// still come.
    fn heard(&mut self, done: bool, engine: &Engine, links: &Links) -> Option<bool> {
        let left = engine.parting().ok().flatten();
        if left.is_none_or(|left| !left.done) {
            self.out_since = None;
        } else if left.is_some_and(|left| !left.keep) {
            // Whoever took us out first hears that we know, or their app would go on trying to tell us.
            let since = *self.out_since.get_or_insert_with(Instant::now);
            return (since.elapsed() >= DELETE_LEFT_AFTER).then_some(true);
        }
        if !engine.has_something_to_delete() {
            return None;
        }
        let told = Self::told(links);
        let roster = engine.roster();
        let knows = |m: &MemberId| match engine.is_removed() {
            true => engine.is_member(*m),
            false => *m != engine.me() && roster.is_some_and(|r| r.rank(*m) != Rank::NONE),
        };
        // If there is no other, only we could have brought it back.
        let alone = !engine.is_removed() && !roster.is_some_and(|r| r.members().iter().any(knows));
        if done && (alone || told.iter().any(knows)) {
            return Some(true);
        }
        let awake = self.looked?.duration_since(self.awake_since?);
        (awake >= UNHEARD_WAIT).then_some(false)
    }

    /// Whether we have been on a relay for so long that anyone who is there would have answered.
    fn would_have_heard(&self) -> bool {
        let online = self.looked.zip(self.online_since);
        online.is_some_and(|(now, since)| now.duration_since(since) >= UNHEARD_WAIT)
    }
}

/// The other members we are connected to.
fn others_there(engine: &Engine, links: &Links) -> BTreeSet<MemberId> {
    let me = engine.me();
    let members = links.values().map(|p| p.member);
    members
        .filter(|m| *m != me && engine.is_member(*m))
        .collect()
}

/// Whether another member who has told us what they know takes messages. Someone who is leaving does not.
fn someone_gets_messages(engine: &Engine, links: &Links) -> bool {
    let told = CatchUp::told(links);
    let mut others = told.iter().filter(|m| **m != engine.me());
    others.any(|m| engine.shares_with(*m))
}

/// Notes that we are connected to another member, or whether that was too long ago. Returns whether we
/// may have been removed.
fn note_heard(engine: &mut Engine, links: &Links, catch_up: &CatchUp) -> bool {
    if !others_there(engine, links).is_empty() {
        // If it cannot be saved, it tries again in a second.
        let _ = engine.heard_someone();
        return false;
    }
    if !catch_up.would_have_heard() {
        return false;
    }
    let _ = engine.heard_nothing();
    engine.heard_nobody().unwrap_or(false)
}

/// See `Node::company`. `compared` is who is connected and has told us what they know, and `reached` who
/// has since we started. `long` is whether we have heard from nobody for over a week.
fn company(
    engine: &Engine,
    compared: &BTreeSet<MemberId>,
    reached: &BTreeSet<MemberId>,
    long: bool,
) -> Company {
    let Some(roster) = engine.roster() else {
        return Company::Enough;
    };
    let me = engine.me();
    let others = roster.members().iter().filter(|m| **m != me);
    let mut admins = others
        .clone()
        .filter(|m| roster.rank(**m) != Rank::NONE)
        .peekable();
    if others.clone().next().is_none() {
        Company::Enough
    } else if !others.clone().any(|m| compared.contains(m)) {
        match long {
            true => Company::NobodyForLong,
            false => Company::Nobody,
        }
    } else if admins.peek().is_some() && !admins.any(|m| reached.contains(m)) {
        Company::NoAdmin
    } else {
        Company::Enough
    }
}

/// What the clocks of the members we are connected to say now. Leaves out what they said before `since`.
fn clocks(engine: &Engine, links: &Links, since: Option<Instant>) -> BTreeMap<MemberId, u64> {
    let me = engine.me();
    let mut newest: BTreeMap<MemberId, Clock> = BTreeMap::new();
    for peer in links.values() {
        let Some(clock) = peer.clock else { continue };
        let old = since.is_some_and(|since| clock.at < since);
        if old || peer.member == me || !engine.is_member(peer.member) {
            continue;
        }
        let known = newest.entry(peer.member).or_insert(clock);
        if clock.at > known.at {
            *known = clock;
        }
    }
    newest.iter().map(|(id, c)| (*id, c.now())).collect()
}

/// How often to look after those who are away, in quarters of a second.
const LOOK_AFTER: u64 = 20;

/// Admits people, repairs splits, and deletes old data.
async fn chores(inner: Arc<Inner>, clean: bool) {
    let mut cleaning = Cleaning::new(clean);
    let mut catch_up = CatchUp::default();
    let mut tick = interval(Duration::from_millis(250));
    let mut count = 0u64;
    let mut broken_since: Option<Instant> = None;
    let mut missed = Vec::new();
    loop {
        tick.tick().await;
        count += 1;

        // Everyone who asked in the last quarter second joins in one step.
        let (ready, heard) = {
            let on_relay = inner.on_relay();
            let engine = lock_engine(&inner.engine);
            let links = lock(&inner.links);
            let ready = catch_up.is_done(Instant::now(), on_relay, &engine, &links);
            let before = std::mem::replace(&mut *lock(&inner.awake_since), catch_up.awake_since);
            // What they told us is old now. Some connections survive a short sleep.
            if before.is_some() && before != catch_up.awake_since {
                for peer in links.values() {
                    peer.send_steps(engine.step_ids_for(peer.member).unwrap_or_default());
                }
            }
            (ready, catch_up.heard(ready, &engine, &links))
        };
        let waiting = match ready {
            true => std::mem::take(&mut *lock(&inner.joins)),
            false => Vec::new(),
        };
        // Whoever stopped waiting does not want to join any more.
        let waiting: Vec<_> = {
            let links = lock(&inner.links);
            let still = waiting.into_iter();
            still.filter(|w| links.contains_key(&w.link)).collect()
        };
        if !waiting.is_empty() {
            let links: Vec<_> = waiting.iter().map(|w| (w.link, w.fingerprint)).collect();
            let people = waiting
                .into_iter()
                .map(|w| (w.fingerprint, w.newcomer))
                .collect();
            let _ = lock_engine(&inner.engine).admit(people);
            // They have none of the log yet, so send all of it, in order.
            {
                let engine = lock_engine(&inner.engine);
                let mut peers = lock(&inner.links);
                for (link, invite) in links {
                    let Some(peer) = peers.get(&link).cloned() else {
                        continue;
                    };
                    if !engine.is_member(peer.member) {
                        peer.refuse(match engine.invite_is_valid(&invite) {
                            Ok(false) => Refusal::BadInvite,
                            Ok(true) if engine.cannot_follow().is_some() => Refusal::NeedsUpdate,
                            _ => Refusal::NotNow,
                        });
                        peers.remove(&link);
                        continue;
                    }
                    peer.ask(|a| a.steps = Some(BTreeSet::new()));
                }
            }
            inner.pump(None);
        }

        if count.is_multiple_of(4) {
            let (needed, turn) = {
                let engine = lock_engine(&inner.engine);
                (
                    engine.needs_repair().unwrap_or(false),
                    engine.my_rank().position(),
                )
            };
            if !needed {
                broken_since = None;
            } else if broken_since.get_or_insert_with(Instant::now).elapsed() >= REPAIR_TURN * turn
            {
                let _ = lock_engine(&inner.engine).repair();
                inner.pump(None);
                broken_since = None;
            }
            {
                let mut engine = lock_engine(&inner.engine);
                let ask_all = engine.take_ask_again();
                let now = inner.started.elapsed().as_secs();
                for peer in lock(&inner.links).values() {
                    let mut asking = lock(&peer.asking);
                    let again = asking.ready(now) && peer.behind.swap(false, Ordering::Relaxed);
                    if again {
                        asking.used(now);
                    }
                    if again || ask_all {
                        let have = engine.step_ids_for(peer.member).unwrap_or_default();
                        peer.send_steps(have);
                    }
                }
                // If this fails, it tries again next time.
                let _ = engine.catch_up();
                let links = lock(&inner.links);
                let clocks: Vec<_> = clocks(&engine, &links, None).into_values().collect();
                engine.listening = catch_up.would_have_heard();
                if engine.compare_clocks(&clocks).unwrap_or(false) {
                    cleaning.soon();
                }
                let nobody = note_heard(&mut engine, &links, &catch_up);
                if nobody && !inner.heard_nobody.swap(nobody, Ordering::Relaxed) {
                    let _ = inner.events.send(Event::HeardNobody);
                }
                inner.heard_nobody.store(nobody, Ordering::Relaxed);
                // Whatever fails here is tried again soon.
                if count.is_multiple_of(LOOK_AFTER) {
                    let others = others_there(&engine, &links);
                    // Before we know who was removed, we might encrypt it for them too.
                    if ready && someone_gets_messages(&engine, &links) {
                        let _ = engine.send_waiting();
                    }
                    let _ = engine.note_presence(&others);
                    // It only shows after a moment, and then nothing else may have changed.
                    let found = engine.missed().unwrap_or_default();
                    if found != missed {
                        missed = found;
                        let _ = inner.events.send(Event::StatusChanged);
                    }
                }
                if count.is_multiple_of(KEEP_AGAIN) {
                    // If this fails, the warning stays.
                    let _ = engine.try_to_keep();
                }
            }
            let now = inner.started.elapsed().as_secs();
            cleaning.run(now, heard, &inner.engine, &inner.events);
            let failing = cleaning.is_failing();
            inner.cannot_clean.store(failing, Ordering::Relaxed);
            // It may have asked for something again.
            inner.pump(None);
        }
    }
}

/// When to delete what is too old to keep. Times are in seconds since the start.
struct Cleaning {
    next: u64,
    /// How long to wait after another failure.
    wait: u64,
}

impl Cleaning {
    fn new(clean: bool) -> Self {
        Self {
            next: if clean { CLEAN_EVERY } else { 0 },
            wait: CLEAN_AGAIN,
        }
    }

    /// Something may be due now that was not before.
    fn soon(&mut self) {
        if !self.is_failing() {
            self.next = 0;
        }
    }

    fn is_failing(&self) -> bool {
        self.wait != CLEAN_AGAIN
    }

    /// Cleans up if it is time to. Says so if it cannot, but not again until it has worked. `heard` is
    /// what `CatchUp::heard` says.
    fn run(
        &mut self,
        now: u64,
        heard: Option<bool>,
        engine: &Mutex<Engine>,
        events: &broadcast::Sender<Event>,
    ) {
        let due = now >= self.next;
        if !due && (heard.is_none() || self.is_failing()) {
            return;
        }
        let mut engine = lock_engine(engine);
        let mut result = if due { engine.expire() } else { Ok(()) };
        if let (Ok(()), Some(heard)) = (&result, heard) {
            result = engine.delete_when_due(heard);
        }
        drop(engine);
        if result.is_ok() {
            if due {
                (self.next, self.wait) = (now + CLEAN_EVERY, CLEAN_AGAIN);
            }
            return;
        }
        if !self.is_failing() {
            let _ = events.send(Event::CleanupFailed);
        }
        self.next = now + self.wait;
        self.wait = (2 * self.wait).min(CLEAN_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Marks;

    fn peer(n: u8) -> Peer {
        Peer::new(MemberId([n; 32]), mpsc::unbounded_channel().0)
    }

    #[test]
    fn nobody_is_let_in_before_we_know_what_happened() {
        let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let [mut a, mut b, mut c] = dirs.each_ref().map(|dir| {
            let marks = Marks::Folder(dir.path().join("marks"));
            let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
            let relay = "https://relay.example/".into();
            engine.set_address([1; 32], relay).unwrap();
            engine
        });
        a.create_community().unwrap();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut links = Links::new();
        let new = CatchUp::default;
        assert!(new().is_done(start, true, &a, &links), "nobody to ask");
        let invite = a.create_invite().unwrap();
        let package = b.start_join(&invite).unwrap();
        let mut joins = Vec::new();
        for link in 0..3 {
            let (fingerprint, newcomer) = a.check_join(b.me(), &invite.secret, &package).unwrap();
            let waiting = Waiting {
                link,
                fingerprint,
                newcomer,
            };
            waiting.queue(&mut joins);
        }
        assert_eq!(joins.len(), 1, "they ask again and again");
        let asked = joins.pop().unwrap();
        assert_eq!(asked.link, 2);
        a.admit(vec![(asked.fingerprint, asked.newcomer)]).unwrap();

        // Nobody answers for ten seconds. Time without a relay does not count.
        let mut catch_up = new();
        for (second, on_relay, done) in [
            (0, true, false),
            (4, true, false),
            (8, false, false),
            (9, true, false),
            (13, true, false),
            (17, true, false),
            (19, true, true),
            // Asleep, and then everything starts again.
            (30, true, false),
            (34, true, false),
            (38, true, false),
            (40, true, true),
        ] {
            let is = catch_up.is_done(at(second), on_relay, &a, &links);
            assert_eq!(is, done, "after {second} seconds");
        }

        // Someone who wants to join says that they sent everything, which proves nothing.
        let told = |member| {
            let peer = Peer::new(member, mpsc::unbounded_channel().0);
            peer.told_steps.store(true, Ordering::Relaxed);
            peer
        };
        links.insert(1, told(MemberId([9; 32])));
        let mut catch_up = new();
        assert!(!catch_up.is_done(at(41), true, &a, &links));
        links.insert(2, told(b.me()));
        assert!(catch_up.is_done(at(41), true, &a, &links));
        assert!(!catch_up.is_done(at(60), true, &a, &links), "asleep");
        links.insert(2, told(b.me()));
        assert!(!catch_up.is_done(at(61), false, &a, &links));
        assert!(!catch_up.is_done(at(62), true, &a, &links), "that was old");

        // One of two, who may be the one who was removed.
        let invite = a.create_invite().unwrap();
        let package = c.start_join(&invite).unwrap();
        let asked = a.check_join(c.me(), &invite.secret, &package).unwrap();
        a.admit(vec![asked]).unwrap();
        links.insert(2, told(b.me()));
        assert!(!new().is_done(at(63), true, &a, &links));
        links.insert(3, told(c.me()));
        assert!(new().is_done(at(63), true, &a, &links));
    }

    /// Each connection uses memory, so one person must not open any number of them.
    #[test]
    fn one_person_has_only_a_few_connections() {
        let mut links = HashMap::new();
        add_link(&mut links, 0, peer(1));
        for id in 1..10 {
            add_link(&mut links, id, peer(2));
        }
        let left: BTreeSet<u64> = links.into_keys().collect();
        assert_eq!(left, [0, 7, 8, 9].into(), "keeps the newest");
    }

    #[tokio::test]
    async fn asking_often_costs_no_more_and_the_queue_has_an_exact_limit() {
        let (queue, mut sent) = mpsc::unbounded_channel();
        let peer = Peer { queue, ..peer(1) };
        for n in 0..100 {
            peer.ask(|a| a.steps = Some([HeaderId([n; 32])].into()));
        }
        let asked = std::mem::take(&mut *lock(&peer.asked));
        assert_eq!(
            asked.steps,
            Some([HeaderId([99; 32])].into()),
            "only the last"
        );

        let waiting = || peer.waiting.load(Ordering::Relaxed);
        for _ in 0..4 {
            peer.send_bytes(vec![0; MAX_QUEUE / 4]);
        }
        assert_eq!((sent.len(), waiting()), (4, MAX_QUEUE), "it fits exactly");
        let links = Mutex::new(HashMap::from([(1, peer.clone())]));
        let ends = || timeout(Duration::from_millis(100), until_dropped(&links, 1, &peer));
        assert!(ends().await.is_err());
        peer.send_bytes(vec![0]);
        assert_eq!((sent.len(), waiting()), (4, MAX_QUEUE), "one byte too many");
        assert!(ends().await.is_ok(), "the connection ends");
        // Written, so there is room again.
        let written = sent.try_recv().unwrap().len();
        peer.waiting.fetch_sub(written, Ordering::Relaxed);
        peer.send_bytes(vec![0; written]);
        assert_eq!((sent.len(), waiting()), (4, MAX_QUEUE));
    }

    /// Someone who was removed may still connect, and could ask without pause for what they may
    /// not have.
    #[tokio::test]
    async fn asking_without_pause_does_not_keep_us_busy() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
        engine.create_community().unwrap();
        let nobody = MemberId([1; 32]);
        let everything = BTreeSet::new();
        assert_eq!(engine.missing_steps_for(nobody, &everything).unwrap(), []);
        assert_eq!(
            engine
                .missing_steps_for(engine.me(), &everything)
                .unwrap()
                .len(),
            1
        );

        let engine = Mutex::new(engine);
        let (queue, sent) = mpsc::unbounded_channel();
        let peer = Peer { queue, ..peer(1) };
        let ask = async {
            loop {
                peer.ask(|a| a.steps = Some(BTreeSet::new()));
                sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::select! {
            _ = answer(&engine, &peer) => {}
            () = ask => {}
            () = sleep(ANSWER_PAUSE * 3 / 2) => {}
        }
        let answers = sent.len();
        assert!((4..=8).contains(&answers), "gave {answers} answers");
    }

    /// Our own message may be waiting when something arrives. The two happen on different threads.
    #[test]
    fn only_what_arrived_is_not_sent_back() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
        engine.create_community().unwrap();
        engine.take_outbox();
        let (queue, mut sent) = mpsc::unbounded_channel();
        let peer = Peer {
            queue,
            member: engine.me(),
            ..peer(1)
        };
        let links = HashMap::from([(7, peer)]);
        let mut sends = |engine: &mut Engine, from: (u64, &Item)| {
            send_new(engine, &links, Some(from));
            std::iter::from_fn(|| sent.try_recv().ok()).count()
        };
        let before = engine.post_ids().unwrap();
        engine.send("ours").unwrap();
        let arrived = Item::Post {
            step: engine.log_tip().unwrap(),
            body: vec![1],
        };
        assert_eq!(sends(&mut engine, (7, &arrived)), 1);
        for (link, copies) in [(7, 0), (8, 1)] {
            engine.send("again").unwrap();
            let new = engine.posts_missing_from(&before).unwrap().pop().unwrap();
            assert_eq!(sends(&mut engine, (link, &new)), copies);
        }
    }

    /// They may have read it since they last said what they have.
    #[tokio::test]
    async fn unconfirmed_messages_are_offered_to_those_who_have_them() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
        engine.create_community().unwrap();
        engine.send("hello").unwrap();
        let (queue, mut sent) = mpsc::unbounded_channel();
        let peer = Peer {
            queue,
            member: engine.me(),
            ..peer(1)
        };
        let have = engine.post_ids().unwrap();
        let post = engine.unconfirmed_posts().unwrap()[0];
        let engine = Mutex::new(engine);
        for expected in [1, 0] {
            peer.ask(|a| a.posts = Some(have.clone()));
            tokio::select! {
                _ = answer(&engine, &peer) => {}
                () = sleep(ANSWER_PAUSE / 2) => {}
            }
            let mut offered = 0;
            while let Ok(frame) = sent.try_recv() {
                if let Ok(Some(Frame::Item(item))) = decode_frame(&frame) {
                    assert_eq!(item.post_id(), Some(post));
                    offered += 1;
                }
            }
            assert_eq!(offered, expected);
            let now = Instant::now();
            lock_engine(&engine).confirm(post, now, now).unwrap();
        }
    }

    /// Someone who was removed may still connect, and confirmations are cheap to send.
    #[test]
    fn a_confirmation_that_changes_nothing_costs_no_more() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
        engine.create_community().unwrap();
        engine.send("hello").unwrap();
        let (me, post) = (engine.me(), engine.unconfirmed_posts().unwrap()[0]);
        let engine = Mutex::new(engine);
        let changes = |member, post| {
            let from = Peer { member, ..peer(1) };
            let mut pumped = false;
            stored(&engine, &from, post, || pumped = true).unwrap();
            pumped
        };
        assert!(!changes(MemberId([1; 32]), post), "not a member");
        assert!(!changes(me, PostId([1; 32])), "no such post");
        assert!(changes(me, post), "the first");
        assert!(!changes(me, post), "said already");
    }

    /// Others who were away may not know either that it was brought back.
    #[test]
    fn a_deleted_channel_goes_only_after_hearing_from_someone_who_would_know() {
        let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let mut engines = dirs.each_ref().map(|dir| {
            let marks = Marks::Folder(dir.path().join("marks"));
            let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
            let relay = "https://relay.example/".into();
            engine.set_address([1; 32], relay).unwrap();
            engine
        });
        let [a, b, c] = &mut engines;
        a.create_community().unwrap();
        for joiner in [&mut *b, &mut *c] {
            let invite = a.create_invite().unwrap();
            let package = joiner.start_join(&invite).unwrap();
            let asked = a.check_join(joiner.me(), &invite.secret, &package);
            a.admit(vec![asked.unwrap()]).unwrap();
        }
        let channel = a.make_channel("plans").unwrap();
        for joiner in [&mut *b, &mut *c] {
            for step in a.steps_missing_from(&BTreeSet::new()).unwrap() {
                joiner.receive(step).unwrap();
            }
        }
        a.delete_channel(channel).unwrap();
        for step in a.steps_missing_from(&b.step_ids().unwrap()).unwrap() {
            b.receive(step).unwrap();
        }
        let heard = |engine: &Engine, from: &[MemberId]| {
            let links = from.iter().enumerate().map(|(n, member)| {
                let peer = Peer::new(*member, mpsc::unbounded_channel().0);
                peer.told_steps.store(true, Ordering::Relaxed);
                (n as u64, peer)
            });
            CatchUp::default().heard(true, engine, &links.collect())
        };
        assert_eq!(heard(b, &[c.me()]), None, "only an ordinary member");
        assert_eq!(heard(b, &[c.me(), a.me()]), Some(true));
        assert_eq!(heard(a, &[]), Some(true), "nobody else could");
        a.set_admins(vec![c.me()]).unwrap();
        assert_eq!(heard(a, &[b.me()]), None);
        assert_eq!(heard(a, &[c.me()]), Some(true));
    }

    /// With a clock that jumped ahead, and after a week without the others.
    #[test]
    fn only_members_count_as_company_and_for_the_time() {
        let dirs = [(); 2].map(|()| tempfile::tempdir().unwrap());
        let [mut a, mut b] = dirs.each_ref().map(|dir| {
            let marks = Marks::Folder(dir.path().join("marks"));
            let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
            let relay = "https://relay.example/".into();
            engine.set_address([1; 32], relay).unwrap();
            engine
        });
        a.create_community().unwrap();
        let invite = a.create_invite().unwrap();
        let package = b.start_join(&invite).unwrap();
        let asked = a.check_join(b.me(), &invite.secret, &package);
        a.admit(vec![asked.unwrap()]).unwrap();
        a.expire().unwrap();

        let start = Instant::now();
        let with = |member, time| Peer {
            clock: Some(Clock { time, at: start }),
            ..Peer::new(member, mpsc::unbounded_channel().0)
        };
        let mut links = Links::from([(1, with(MemberId([9; 32]), 5)), (2, with(a.me(), 6))]);
        assert!(clocks(&a, &links, None).is_empty());
        let about = About::us(1234);
        assert_eq!(about.version(), Some(APP_VERSION));
        let said = about.clock().unwrap();
        assert!(said.now() - 1234 < 60);
        let later = Peer {
            clock: Some(said),
            ..with(b.me(), 0)
        };
        links.insert(3, with(b.me(), 7));
        links.insert(4, later);
        let now = clocks(&a, &links, None);
        assert!(
            now.len() == 1 && now[&b.me()] >= 1234,
            "the newest of theirs"
        );
        let awake = Some(start + Duration::from_secs(3600));
        assert!(clocks(&a, &links, awake).is_empty(), "the PC slept since");

        assert!(!someone_gets_messages(&a, &links), "nobody told us yet");
        for peer in links.values() {
            peer.told_steps.store(true, Ordering::Relaxed);
        }
        assert!(someone_gets_messages(&a, &links));
        let only_strangers = Links::from([1, 2].map(|link| (link, links[&link].clone())));
        assert!(!someone_gets_messages(&a, &only_strangers));
        for step in a.steps_missing_from(&BTreeSet::new()).unwrap() {
            b.receive(step).unwrap();
        }
        b.leave(true).unwrap();
        for item in b.leaves_missing_from(&BTreeMap::new()) {
            a.receive(item).unwrap();
        }
        assert!(a.is_member(b.me()) && !someone_gets_messages(&a, &links));

        let online = |seconds| CatchUp {
            online_since: Some(start),
            looked: Some(start + Duration::from_secs(seconds)),
            ..Default::default()
        };
        a.listening = true;
        a.clock_offset = 8 * 24 * 60 * 60;
        assert!(!note_heard(&mut a, &links, &online(700)));
        // That was saved, so the week starts again.
        links.remove(&3);
        links.remove(&4);
        assert!(!note_heard(&mut a, &links, &online(700)));
        for _ in 0..8 {
            a.clock_offset += 24 * 60 * 60;
            a.expire().unwrap();
            assert!(!note_heard(&mut a, &links, &online(500)), "just started");
        }
        assert!(!note_heard(&mut a, &links, &online(700)), "the second day");
        a.clock_offset += 24 * 60 * 60;
        a.expire().unwrap();
        assert!(note_heard(&mut a, &links, &online(700)));
        assert!(!note_heard(&mut a, &links, &CatchUp::default()), "offline");
    }

    /// One wrong clock must not make everyone think that theirs is.
    #[test]
    fn a_wrong_clock_is_blamed_on_the_right_person() {
        let people = |times: &[u64]| -> BTreeMap<_, _> {
            let each = times.iter().enumerate();
            each.map(|(n, t)| (MemberId([n as u8; 32]), *t)).collect()
        };
        let now = 1_000_000;
        let (near, edge) = (now + 5, now + CLOCKS_APART);
        let (far, farther) = (edge + 1, now + 90_000);
        let all = |n: u8| WrongClock::Someones((0..n).map(|n| MemberId([n; 32])).collect());
        for (theirs, expected) in [
            (&[][..], None),
            (&[near], None),
            (&[edge], None),
            (&[far], Some(all(1))),
            (&[now - CLOCKS_APART - 1], Some(all(1))),
            (&[far, far], Some(WrongClock::Ours)),
            (&[far, near], None),
            (&[far, farther], Some(all(2))),
            (&[far, far, near], None),
            (&[far, far, far, near], Some(WrongClock::Ours)),
            (&[0, u64::MAX], Some(all(2))),
        ] {
            assert_eq!(compare(now, &people(theirs)), expected, "{theirs:?}");
        }
    }

    #[test]
    fn who_was_heard_before_the_group_is_changed() {
        let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let [mut a, mut b, mut c] = dirs.each_ref().map(|dir| {
            let marks = Marks::Folder(dir.path().join("marks"));
            let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
            let relay = "https://relay.example/".into();
            engine.set_address([1; 32], relay).unwrap();
            engine
        });
        let of = |ids: &[MemberId]| -> BTreeSet<_> { ids.iter().copied().collect() };
        let none = of(&[]);
        assert_eq!(
            company(&a, &none, &none, false),
            Company::Enough,
            "no group"
        );
        a.create_community().unwrap();
        assert_eq!(
            company(&a, &none, &none, false),
            Company::Enough,
            "nobody else"
        );
        for joiner in [&mut b, &mut c] {
            let stranger = of(&[joiner.me()]);
            let expected = match a.roster().unwrap().members().len() {
                1 => Company::Enough,
                _ => Company::Nobody,
            };
            assert_eq!(company(&a, &stranger, &stranger, false), expected);
            let invite = a.create_invite().unwrap();
            let package = joiner.start_join(&invite).unwrap();
            let asked = a.check_join(joiner.me(), &invite.secret, &package);
            a.admit(vec![asked.unwrap()]).unwrap();
        }
        let (bob, cara) = (b.me(), c.me());
        let (only_bob, only_cara) = (of(&[bob]), of(&[cara]));
        let stranger = of(&[MemberId([9; 32]), a.me()]);
        assert_eq!(
            company(&a, &none, &only_bob, false),
            Company::Nobody,
            "he left"
        );
        assert_eq!(company(&a, &stranger, &stranger, false), Company::Nobody);
        assert_eq!(company(&a, &only_bob, &only_bob, false), Company::Enough);
        a.set_admins(vec![cara]).unwrap();
        assert_eq!(company(&a, &only_bob, &only_bob, false), Company::NoAdmin);
        assert_eq!(
            company(&a, &only_bob, &of(&[bob, cara]), false),
            Company::Enough
        );
        assert_eq!(company(&a, &only_cara, &only_cara, false), Company::Enough);

        // They may never come back.
        assert_eq!(company(&a, &none, &none, true), Company::NobodyForLong);
        assert_eq!(company(&a, &only_cara, &only_cara, true), Company::Enough);
        assert_eq!(company(&a, &only_bob, &only_bob, true), Company::NoAdmin);
    }

    /// Connections from before the PC slept may be dead, and those without a relay are.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_heard_before_a_sleep_is_old() {
        // With QUIC, shutting this relay down sometimes leaves its connections open.
        let relay = iroh::test_utils::run_relay_server_with(false).await;
        let (relays, _url, relay) = relay.unwrap();
        let dirs = [(); 2].map(|()| tempfile::tempdir().unwrap());
        let mut nodes = Vec::new();
        for dir in &dirs {
            let marks = Marks::Folder(dir.path().join("marks"));
            let engine = Engine::open_with(dir.path(), None, marks).unwrap();
            let relays = Relays::Test(relays.clone());
            nodes.push(Node::start(engine, relays).await.unwrap());
        }
        let (b, a) = (nodes.pop().unwrap(), nodes.pop().unwrap());
        async fn until(what: &str, done: impl Fn() -> bool) {
            let started = Instant::now();
            while !done() {
                assert!(started.elapsed() < Duration::from_secs(60), "never: {what}");
                sleep(Duration::from_millis(5)).await;
            }
        }
        until("an address", || a.with(|e| e.is_online())).await;
        a.with(|e| e.create_community()).unwrap();
        let invite = a.with(|e| e.create_invite()).unwrap();
        b.join(&invite).await.unwrap();
        until("together", || a.company() == Company::Enough).await;
        until("a look at the clock", || {
            lock(&a.inner.awake_since).is_some()
        })
        .await;

        // As if it slept until now. The chores then see another time than theirs, and ask again.
        let last = || lock(&a.inner.reached).get(&b.with(|e| e.me())).copied();
        let before = last();
        until("what it heard is old", || {
            *lock(&a.inner.awake_since) = Some(Instant::now());
            a.company() == Company::Nobody
        })
        .await;
        until("it asks again", || last() > before).await;
        until("together again", || a.company() == Company::Enough).await;

        relay.shutdown().await.unwrap();
        until("no relay", || !a.on_relay()).await;
        assert_eq!(a.company(), Company::Nobody);
        a.stop().await;
        b.stop().await;
    }

    /// They may have been let back in while the app was closed or the PC asleep.
    #[test]
    fn a_removed_persons_chat_goes_only_after_hearing_from_the_group() {
        let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let [mut a, mut b, mut c] = dirs.each_ref().map(|dir| {
            let marks = Marks::Folder(dir.path().join("marks"));
            let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
            let relay = "https://relay.example/".into();
            engine.set_address([1; 32], relay).unwrap();
            engine
        });
        a.create_community().unwrap();
        for joiner in [&mut b, &mut c] {
            let invite = a.create_invite().unwrap();
            let package = joiner.start_join(&invite).unwrap();
            let asked = a.check_join(joiner.me(), &invite.secret, &package);
            a.admit(vec![asked.unwrap()]).unwrap();
            for step in a.steps_missing_from(&BTreeSet::new()).unwrap() {
                joiner.receive(step).unwrap();
            }
        }
        assert!(b.is_current());
        a.remove(b.me()).unwrap();
        for step in a.steps_missing_from(&b.step_ids().unwrap()).unwrap() {
            b.receive(step).unwrap();
        }
        assert!(b.is_removed());

        let start = Instant::now();
        let told = |member| {
            let peer = Peer::new(member, mpsc::unbounded_channel().0);
            peer.told_steps.store(true, Ordering::Relaxed);
            peer
        };
        let (mut links, mut catch_up) = (Links::new(), CatchUp::default());
        let mut at = |second, links: &Links, engine: &Engine| {
            let now = start + Duration::from_secs(second);
            let done = catch_up.is_done(now, true, engine, links);
            catch_up.heard(done, engine, links)
        };
        links.insert(1, told(MemberId([9; 32])));
        for second in (0..=12).step_by(4) {
            assert_eq!(at(second, &links, &b), None, "nobody in the group");
        }
        links.insert(2, told(a.me()));
        assert_eq!(at(16, &links, &b), Some(true));
        assert_eq!(at(16, &links, &a), None, "still in the group");
        assert_eq!(at(60, &links, &b), None, "asleep");
        for second in (64..660).step_by(4) {
            assert_eq!(at(second, &links, &b), None, "after {second} seconds");
        }
        assert_eq!(at(660, &links, &b), Some(false), "ten minutes awake");

        // It does not wait for the next hourly cleaning, or go on trying each second if it fails.
        b.clock_offset = 8 * 24 * 60 * 60;
        let db = tetherless_store::open(dirs[1].path(), None).unwrap();
        let set = |sql: &str| db.execute_batch(sql).unwrap();
        set("CREATE TRIGGER full BEFORE DELETE ON steps BEGIN SELECT RAISE(ABORT, 'full'); END");
        let b = Mutex::new(b);
        let (events, mut seen) = broadcast::channel(4);
        let mut cleaning = Cleaning::new(true);
        for now in 1..CLEAN_AGAIN {
            cleaning.run(now, None, &b, &events);
            cleaning.run(now, Some(false), &b, &events);
        }
        assert!(seen.try_recv().is_err() && lock_engine(&b).is_removed());
        for now in 0..CLEAN_AGAIN {
            cleaning.run(100 + now, Some(true), &b, &events);
        }
        assert_eq!(seen.try_recv().unwrap(), Event::CleanupFailed);
        assert!(seen.try_recv().is_err() && cleaning.is_failing());
        set("DROP TRIGGER full");
        cleaning.run(100 + CLEAN_AGAIN, Some(true), &b, &events);
        assert!(lock_engine(&b).community().is_none() && !cleaning.is_failing());
    }

    /// Keys that should be gone but are not must never go unnoticed.
    #[test]
    fn a_failed_cleanup_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
        engine.create_community().unwrap();
        let engine = Mutex::new(engine);
        let (events, mut seen) = broadcast::channel(4);
        let db = tetherless_store::open(dir.path(), None).unwrap();
        let set = |sql: &str| db.execute_batch(sql).unwrap();
        let mut cleaning = Cleaning::new(true);
        let mut failures = |from: u64, to: u64| {
            for now in from..to {
                cleaning.run(now, None, &engine, &events);
            }
            let said = std::iter::from_fn(|| seen.try_recv().ok()).count();
            // The window shows a warning for as long as it is failing.
            (said, cleaning.is_failing())
        };
        let old = "INSERT INTO invites VALUES (randomblob(32), 0)";
        let left = || -> i64 {
            db.query_row("SELECT count(*) FROM invites", [], |r| r.get(0))
                .unwrap()
        };
        set("CREATE TRIGGER full BEFORE DELETE ON invites BEGIN SELECT RAISE(ABORT, 'full'); END");
        set(old);
        assert_eq!(failures(0, CLEAN_EVERY), (0, false), "not due yet");
        assert_eq!(
            failures(CLEAN_EVERY, CLEAN_EVERY + 100),
            (1, true),
            "said once"
        );
        set("DROP TRIGGER full");
        assert_eq!(
            (failures(CLEAN_EVERY + 100, CLEAN_EVERY + 200), left()),
            ((0, false), 0)
        );

        // Back to once an hour, and a new problem is reported again.
        set(old);
        failures(CLEAN_EVERY + 200, 2 * CLEAN_EVERY);
        assert_eq!(left(), 1, "not due again yet");
        set("CREATE TRIGGER full BEFORE DELETE ON invites BEGIN SELECT RAISE(ABORT, 'full'); END");
        assert_eq!(failures(2 * CLEAN_EVERY, 3 * CLEAN_EVERY), (1, true));
    }

    /// A panic half-way through a change must not leave later changes unsaved.
    #[test]
    fn a_panic_does_not_lose_later_changes() {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let marks = Marks::Folder(dir.path().join("marks"));
            Engine::open_with(dir.path(), None, marks).unwrap()
        };
        let mut engine = open();
        engine.create_community().unwrap();
        let shared = Arc::new(Mutex::new(engine));
        let other = shared.clone();
        std::thread::spawn(move || {
            other.lock().unwrap().together(|e| -> Result<(), Error> {
                e.send("never sent")?;
                panic!("on purpose");
            })
        })
        .join()
        .unwrap_err();

        lock_engine(&shared).send("kept").unwrap();
        assert_eq!(lock_engine(&shared).take_outbox().len(), 1);
        drop(shared);
        let kept: Vec<_> = open().messages().unwrap();
        assert_eq!(kept.len(), 1, "what we sent is still there after a restart");
        assert_eq!(kept[0].text, "kept");
    }

    /// The other PC answers there now.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_moved_copy_goes_silent_even_if_it_gets_no_other_address() {
        let relay = iroh::test_utils::run_relay_server_with(false).await;
        let (relays, _url, _server) = relay.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let engine = Engine::open_with(dir.path(), None, marks).unwrap();
        let node = Node::start(engine, Relays::Test(relays)).await.unwrap();
        let until = async |on: bool| {
            let started = Instant::now();
            while node.on_relay() != on {
                assert!(started.elapsed() < Duration::from_secs(30), "never {on}");
                sleep(Duration::from_millis(50)).await;
            }
        };
        until(true).await;
        node.inner.no_new_nets.store(true, Ordering::Relaxed);
        node.with(Engine::stop_for_test);
        until(false).await;
        // It gets one as soon as it can.
        node.inner.no_new_nets.store(false, Ordering::Relaxed);
        until(true).await;
        node.stop().await;
    }
}
