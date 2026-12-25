//! Runs an engine over real connections: finds members, passes items on, and does repairs.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tetherless_core::{HeaderId, MemberId};
use tetherless_crypto::{ConnectionProof, Invite, InviteSecret, Newcomer, Side};
use tetherless_net::{Link, Net, Reader, Relays, Writer};
use tokio::{
    sync::{Semaphore, broadcast, mpsc},
    task::JoinSet,
    time::{interval, sleep, timeout},
};

use crate::{Contact, Engine, Error, Event, Item, PostId, engine::MAX_LISTED};

const HANDSHAKE_WAIT: Duration = Duration::from_secs(20);
const JOIN_WAIT: Duration = Duration::from_secs(60);
/// Largest frame before a peer has proved who they are.
const MAX_HELLO: usize = 32 * 1024;
const MAX_FRAME: usize = 8 * 1024 * 1024;
const _: () = assert!(MAX_LISTED * size_of::<PostId>() + 16 < MAX_FRAME);
const MAX_HANDSHAKES: usize = 32;
/// A peer this far behind on reading is disconnected, and catches up when it returns.
const MAX_QUEUE: usize = 60_000;
/// How long each admin leaves the ones ranked above to make a repair first.
const REPAIR_TURN: Duration = Duration::from_secs(3);

#[derive(Serialize, Deserialize)]
enum Frame {
    /// From the dialler. `invite` is the fingerprint of an invite secret, never the secret.
    Hello {
        community: HeaderId,
        proof: ConnectionProof,
        invite: Option<[u8; 32]>,
    },
    /// From the listener, once it knows the dialler.
    Ready {
        proof: ConnectionProof,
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
}

fn encode(frame: &Frame) -> Vec<u8> {
    postcard::to_allocvec(frame).expect("frames always encode")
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

/// The sending side of one connection.
#[derive(Clone)]
struct Peer {
    member: MemberId,
    queue: mpsc::UnboundedSender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
    /// Something arrived out of order, so ask again for what we lack.
    behind: Arc<AtomicBool>,
}

impl Peer {
    /// False when the connection is gone or hopelessly slow.
    fn send(&self, frame: &Frame) -> bool {
        self.waiting.fetch_add(1, Ordering::Relaxed) < MAX_QUEUE
            && self.queue.send(encode(frame)).is_ok()
    }
}

struct Waiting {
    link: u64,
    fingerprint: [u8; 32],
    newcomer: Newcomer,
}

struct Inner {
    engine: Mutex<Engine>,
    net: Net,
    links: Mutex<HashMap<u64, Peer>>,
    joins: Mutex<Vec<Waiting>>,
    events: broadcast::Sender<Event>,
    next: AtomicUsize,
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
        let net = Net::start(engine.endpoint_secret()?, relays).await?;
        engine.expire()?;
        engine.take_outbox();
        let inner = Arc::new(Inner {
            engine: Mutex::new(engine),
            net,
            links: Mutex::default(),
            joins: Mutex::default(),
            events: broadcast::channel(1024).0,
            next: AtomicUsize::new(0),
        });
        let mut tasks = JoinSet::new();
        tasks.spawn(share_address(inner.clone()));
        tasks.spawn(accept_loop(inner.clone()));
        tasks.spawn(dial_loop(inner.clone()));
        tasks.spawn(chores(inner.clone()));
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
        let package = self.with(|e| e.start_join(invite))?;
        let contact = Contact {
            member: invite.inviter,
            endpoint: invite.relay_only_endpoint,
            relay: invite.relay_url.clone(),
        };
        let link = self
            .inner
            .net
            .connect(&contact.endpoint, &contact.relay)
            .await?;
        self.with(|e| e.save_contact(&contact))?;
        let join = Some((invite.secret.clone(), package));
        let run = dialled(self.inner.clone(), link, contact.member, join);
        tokio::pin!(run);
        let started = Instant::now();
        loop {
            tokio::select! {
                _ = &mut run => return Err(Error::NotAdmitted),
                () = sleep(Duration::from_millis(50)) => {}
            }
            if self.with(|e| e.is_current()) {
                // The connection ends here. The dial loop makes a normal one straight away.
                return Ok(());
            }
            if started.elapsed() > JOIN_WAIT {
                return Err(Error::NotAdmitted);
            }
        }
    }

    pub fn connected(&self) -> BTreeSet<MemberId> {
        lock(&self.inner.links).values().map(|p| p.member).collect()
    }

    pub async fn stop(mut self) {
        self.tasks.abort_all();
        self.inner.net.close().await;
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
    /// Sends new items to every connected peer who may have them, except where they came from.
    fn pump(&self, from: Option<u64>) {
        let mut engine = lock_engine(&self.engine);
        for event in engine.take_events() {
            // Nobody listening is fine. Everything is in the database.
            let _ = self.events.send(event);
        }
        let mut links = lock(&self.links);
        for item in engine.take_outbox() {
            let mut lost = Vec::new();
            for (id, peer) in links.iter().filter(|(id, _)| Some(**id) != from) {
                if engine.may_send(peer.member, &item) && !peer.send(&Frame::Item(item.clone())) {
                    lost.push(*id);
                }
            }
            for id in lost {
                links.remove(&id);
            }
        }
    }

    fn channel_hello(&self, link: &Link, invite: Option<[u8; 32]>) -> Result<Frame, Error> {
        let engine = lock_engine(&self.engine);
        Ok(Frame::Hello {
            community: engine.community().ok_or(Error::NotMember)?,
            proof: engine
                .identity()
                .prove_connection(Side::Dialler, &link.channel)?,
            invite,
        })
    }

    /// Decides whether to talk to an incoming peer, before revealing who we are.
    fn check_hello(&self, link: &Link, hello: Frame) -> Result<(MemberId, Frame, bool), Error> {
        let Frame::Hello {
            community,
            proof,
            invite,
        } = hello
        else {
            return Err(Error::BadItem);
        };
        let engine = lock_engine(&self.engine);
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
        Ok((member, Frame::Ready { proof }, invited))
    }
}

/// Tells members where to reach us, once we have a relay and whenever it changes.
async fn share_address(inner: Arc<Inner>) {
    let mut known: Option<String> = None;
    loop {
        let (endpoint, relay) = inner.net.address(known.as_deref()).await;
        // If this fails, the address is still kept for invites, and is shared at the next start.
        let _ = lock_engine(&inner.engine).set_address(endpoint, relay.clone());
        inner.pump(None);
        known = Some(relay);
    }
}

async fn accept_loop(inner: Arc<Inner>) {
    let limit = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    let mut running = JoinSet::new();
    while let Some(incoming) = inner.net.accept().await {
        while running.try_join_next().is_some() {}
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let inner = inner.clone();
        running.spawn(async move {
            let greeting = async {
                let mut link = incoming.finish().await?;
                let hello = decode(&link.reader.read(MAX_HELLO).await?)?;
                let (member, ready, invited) = inner.check_hello(&link, hello)?;
                link.writer.write(&encode(&ready)).await?;
                Ok::<_, Error>((link, member, invited))
            };
            let greeted = timeout(HANDSHAKE_WAIT, greeting).await;
            drop(permit);
            if let Ok(Ok((link, member, invited))) = greeted {
                run_link(inner, link, member, invited).await;
            }
        });
    }
}

/// Greets a peer we dialled, checks they are who we expected, then exchanges items.
async fn dialled(
    inner: Arc<Inner>,
    mut link: Link,
    expected: MemberId,
    join: Option<(InviteSecret, Vec<u8>)>,
) {
    let greeting = async {
        let hello = inner.channel_hello(&link, join.as_ref().map(|(s, _)| s.fingerprint()))?;
        link.writer.write(&encode(&hello)).await?;
        let Frame::Ready { proof } = decode(&link.reader.read(MAX_HELLO).await?)? else {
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
        if let Some((secret, package)) = join {
            link.writer
                .write(&encode(&Frame::Join { secret, package }))
                .await?;
        }
        Ok(())
    };
    if let Ok(Ok(())) = timeout(HANDSHAKE_WAIT, greeting).await {
        run_link(inner, link, expected, false).await;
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

async fn run_link(inner: Arc<Inner>, link: Link, member: MemberId, invited: bool) {
    let (queue, outgoing) = mpsc::unbounded_channel();
    let peer = Peer {
        member,
        queue,
        waiting: Arc::default(),
        behind: Arc::default(),
    };
    let id = inner.next.fetch_add(1, Ordering::Relaxed) as u64;
    lock(&inner.links).insert(id, peer.clone());
    let _registered = Registered {
        inner: inner.clone(),
        id,
    };

    // Dropping the listed copy when a peer is too slow must also end the connection.
    let waiting = peer.waiting.clone();
    let have = lock_engine(&inner.engine).step_ids_for(member);
    if let Ok(have) = have {
        peer.send(&Frame::HaveSteps(have));
    }
    tokio::select! {
        _ = write_all(link.writer, outgoing, waiting) => {}
        _ = read_all(&inner, link.reader, &peer, id, invited) => {}
        () = until_dropped(&inner, id) => {}
    }
}

async fn until_dropped(inner: &Inner, id: u64) {
    while lock(&inner.links).contains_key(&id) {
        sleep(Duration::from_secs(1)).await;
    }
}

async fn write_all(
    mut writer: Writer,
    mut outgoing: mpsc::UnboundedReceiver<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
) -> Result<(), Error> {
    while let Some(frame) = outgoing.recv().await {
        writer.write(&frame).await?;
        waiting.fetch_sub(1, Ordering::Relaxed);
    }
    Ok(())
}

async fn read_all(
    inner: &Inner,
    mut reader: Reader,
    peer: &Peer,
    link: u64,
    invited: bool,
) -> Result<(), Error> {
    loop {
        match decode(&reader.read(MAX_FRAME).await?)? {
            Frame::Join { secret, package } if invited => {
                let (fingerprint, newcomer) =
                    lock_engine(&inner.engine).check_join(peer.member, &secret, &package)?;
                lock(&inner.joins).push(Waiting {
                    link,
                    fingerprint,
                    newcomer,
                });
            }
            Frame::HaveSteps(have) => {
                {
                    let engine = lock_engine(&inner.engine);
                    for item in engine.steps_missing_from(&have)? {
                        if engine.may_send(peer.member, &item) {
                            peer.send(&Frame::Item(item));
                        }
                    }
                }
                peer.send(&Frame::StepsDone);
            }
            Frame::StepsDone => {
                let engine = lock_engine(&inner.engine);
                // A removed member must not learn even how many messages there are.
                if engine.may_post(peer.member) {
                    peer.send(&Frame::HavePosts(engine.post_ids()?));
                }
            }
            Frame::HavePosts(have) => {
                let engine = lock_engine(&inner.engine);
                // Reading every post for someone who may have none would be wasted work.
                if !engine.may_post(peer.member) {
                    continue;
                }
                for item in engine.posts_missing_from(&have)? {
                    if engine.may_send(peer.member, &item) {
                        peer.send(&Frame::Item(item));
                    }
                }
            }
            Frame::Item(Item::Post { .. }) if !lock_engine(&inner.engine).may_post(peer.member) => {
            }
            Frame::Item(item) => {
                let result = lock_engine(&inner.engine).receive(item);
                inner.pump(Some(link));
                match result {
                    Ok(Some(id)) => drop(peer.send(&Frame::Stored(id))),
                    Ok(None) => {}
                    Err(Error::OutOfOrder) => peer.behind.store(true, Ordering::Relaxed),
                    Err(Error::Full) => {}
                    Err(e) => return Err(e),
                }
            }
            Frame::Stored(id) => {
                let mut engine = lock_engine(&inner.engine);
                if engine.is_member(peer.member) {
                    engine.mark_held(id)?;
                }
            }
            Frame::Hello { .. } | Frame::Ready { .. } | Frame::Join { .. } => {
                return Err(Error::BadItem);
            }
        }
    }
}

/// Keeps trying to reach every member we are not connected to.
async fn dial_loop(inner: Arc<Inner>) {
    let mut retry: HashMap<MemberId, (Instant, Duration)> = HashMap::new();
    let mut running = JoinSet::new();
    let dialling: Arc<Mutex<BTreeSet<MemberId>>> = Arc::default();
    let mut tick = interval(Duration::from_millis(500));
    loop {
        tick.tick().await;
        while running.try_join_next().is_some() {}
        let (contacts, me) = {
            let engine = lock_engine(&inner.engine);
            // A person still joining talks only to their inviter, inside `Node::join`.
            let contacts = if engine.roster().is_some() {
                engine.contacts()
            } else {
                Ok(vec![])
            };
            (contacts.unwrap_or_default(), engine.me())
        };
        let connected: BTreeSet<_> = lock(&inner.links).values().map(|p| p.member).collect();
        for contact in contacts {
            let member = contact.member;
            if member == me || connected.contains(&member) || lock(&dialling).contains(&member) {
                continue;
            }
            let (next, wait) = retry
                .entry(member)
                .or_insert((Instant::now(), Duration::from_secs(1)));
            if Instant::now() < *next {
                continue;
            }
            *next = Instant::now() + *wait;
            *wait = (*wait * 2).min(Duration::from_secs(60));
            lock(&dialling).insert(member);
            let (inner, dialling) = (inner.clone(), dialling.clone());
            running.spawn(async move {
                let link = inner.net.connect(&contact.endpoint, &contact.relay).await;
                lock(&dialling).remove(&member);
                if let Ok(link) = link {
                    dialled(inner, link, member, None).await;
                }
            });
        }
        // Someone who was reachable gets a quick retry if they drop off.
        for member in connected {
            retry.remove(&member);
        }
    }
}

/// Admits people, repairs splits, and deletes old data.
async fn chores(inner: Arc<Inner>) {
    let mut tick = interval(Duration::from_millis(250));
    let mut count = 0u64;
    let mut broken_since: Option<Instant> = None;
    loop {
        tick.tick().await;
        count += 1;

        // Everyone who asked in the last quarter second joins in one step.
        let waiting = std::mem::take(&mut *lock(&inner.joins));
        if !waiting.is_empty() {
            let links: Vec<u64> = waiting.iter().map(|w| w.link).collect();
            let people = waiting
                .into_iter()
                .map(|w| (w.fingerprint, w.newcomer))
                .collect();
            let _ = lock_engine(&inner.engine).admit(people);
            // They have none of the log yet, so send all of it, in order.
            {
                let engine = lock_engine(&inner.engine);
                let mut peers = lock(&inner.links);
                for link in links {
                    let Some(peer) = peers.get(&link).cloned() else {
                        continue;
                    };
                    if !engine.is_member(peer.member) {
                        peers.remove(&link);
                        continue;
                    }
                    for item in engine
                        .steps_missing_from(&BTreeSet::new())
                        .unwrap_or_default()
                    {
                        peer.send(&Frame::Item(item));
                    }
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
            let mut engine = lock_engine(&inner.engine);
            let ask_all = engine.take_ask_again();
            for peer in lock(&inner.links).values() {
                if peer.behind.swap(false, Ordering::Relaxed) || ask_all {
                    let have = engine.step_ids_for(peer.member).unwrap_or_default();
                    peer.send(&Frame::HaveSteps(have));
                }
            }
        }
        if count.is_multiple_of(4 * 60 * 60) {
            clean_up(&inner.engine, &inner.events);
            // It may have asked for something again.
            inner.pump(None);
        }
    }
}

/// Deletes what is too old to keep, and says so if it cannot.
fn clean_up(engine: &Mutex<Engine>, events: &broadcast::Sender<Event>) {
    if lock_engine(engine).expire().is_err() {
        let _ = events.send(Event::CleanupFailed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Marks;

    /// Keys that should be gone but are not must never go unnoticed.
    #[test]
    fn a_failed_cleanup_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
        engine.create_community().unwrap();
        let engine = Mutex::new(engine);
        let (events, mut seen) = broadcast::channel(4);
        clean_up(&engine, &events);
        assert!(seen.try_recv().is_err(), "nothing went wrong");

        let db = tetherless_store::open(dir.path(), None).unwrap();
        db.execute_batch("DROP TABLE epochs").unwrap();
        clean_up(&engine, &events);
        assert_eq!(seen.try_recv().unwrap(), Event::CleanupFailed);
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
}
