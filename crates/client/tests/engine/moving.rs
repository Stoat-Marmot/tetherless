//! Backups, and moving a profile to another PC.

use super::*;
use std::path::PathBuf;
use tetherless_client::{Profile, Stopped};

const PHRASE: &str = "correct horse";

fn file(from: &Peer) -> PathBuf {
    from.dir.path().join("my.backup")
}

fn back_up(from: &mut Peer) -> PathBuf {
    let to = file(from);
    from.engine.save_backup(&to, PHRASE).unwrap();
    to
}

/// Opens a backup on another PC, which has no marks of it.
fn restore(backup: &std::path::Path, endpoint: u8) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::claim(dir.path()).unwrap();
    profile.restore(backup, PHRASE, None).unwrap();
    drop(profile);
    let mut engine = open(&dir);
    engine.set_address([endpoint; 32], RELAY.into()).unwrap();
    Peer {
        started: Instant::now(),
        engine,
        dir,
    }
}

pub(super) fn to_another_pc(mut from: Peer, endpoint: u8) -> Peer {
    let backup = back_up(&mut from);
    restore(&backup, endpoint)
}

/// Items go round for a few hours, and admins repair what needs it, as the app does by itself.
pub(super) fn settle(group: &mut [&mut Peer]) {
    for _ in 0..6 {
        let now = group.iter().map(|p| p.engine.clock_offset).max().unwrap() + 30 * 60;
        for p in group.iter_mut() {
            p.engine.clock_offset = now;
            if p.engine.stopped().is_none() {
                p.engine.catch_up().unwrap();
            }
        }
        meet(group);
        // The others wait for whoever is highest.
        let first = group.iter_mut().find(|p| p.engine.needs_repair().unwrap());
        if let Some(admin) = first {
            admin.engine.repair().unwrap();
        }
    }
    meet(group);
}

/// Like `sync`, but also passes on requests, and a stopped copy is not connected to anyone.
fn meet(group: &mut [&mut Peer]) {
    for _ in 0..4 {
        for i in 0..group.len() {
            for j in 0..group.len() {
                if i == j {
                    continue;
                }
                let [a, b] = group.get_disjoint_mut([i, j]).unwrap();
                if a.engine.stopped().is_some() || b.engine.stopped().is_some() {
                    continue;
                }
                give(a, b);
                for item in a.engine.rejoin_requests() {
                    b.engine.receive(item).unwrap();
                }
            }
        }
    }
}

#[test]
fn a_lost_pc_is_replaced_by_its_backup() {
    let [mut a, mut b, mut c, mut d] = four();
    d.say("from the old pc");
    b.say("hello");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    a.engine.set_verified(d.id(), true).unwrap();
    d.engine.set_verified(a.id(), true).unwrap();
    let kept = d.texts();
    assert_eq!(d.engine.last_backup().unwrap(), None);
    let backup = back_up(&mut d);
    assert!(d.engine.last_backup().unwrap().is_some());
    b.say("after the backup");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);

    let id = d.id();
    let mut new = restore(&backup, 9);
    drop(d);
    assert_eq!(new.id(), id);
    assert_eq!(new.texts(), kept, "can be read before anyone is there");
    assert!(new.engine.last_backup().unwrap().is_some());
    assert!(new.engine.is_moving() && new.engine.stopped().is_none());
    assert!(new.engine.send("too early").is_err());
    assert!(new.engine.save_backup(&file(&new), PHRASE).is_err());

    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert_together(&[&a, &b, &c, &new]);
    assert!(!new.engine.is_moving());
    new.say("from the new pc");
    sync(&mut [&mut a, &mut b, &mut c, &mut new]);
    // What was written in between comes too, as for anyone who was away.
    assert_eq!(sorted(new.texts()), sorted(a.texts()));
    assert!(new.texts().contains(&"after the backup".into()));
    assert!(a.engine.is_verified(id).unwrap() && new.engine.is_verified(a.id()).unwrap());

    // Everyone hears of it once, except those who moved.
    for p in [&mut a, &mut b, &mut c] {
        let moves = p.engine.new_moves().unwrap();
        assert_eq!(moves.len(), 1);
        assert_eq!((moves[0].member, moves[0].number), (id, 1));
        p.engine.saw_move(id, 1).unwrap();
        assert!(p.engine.new_moves().unwrap().is_empty());
    }
    assert!(new.engine.new_moves().unwrap().is_empty());
    a = a.restart();
    assert!(a.engine.new_moves().unwrap().is_empty());
    new = new.restart();
    new.say("still me");
}

#[test]
fn moving_locks_the_old_copy_and_the_group_then_drops_it() {
    let [mut a, mut b, mut c, mut d] = four();
    d.say("before");
    let to = file(&d);
    d.engine.move_away(&to, PHRASE).unwrap();
    assert!(d.engine.take_events().contains(&Event::Stopped));
    assert_eq!(d.engine.stopped(), Some(Stopped::Retired));
    assert!(matches!(d.engine.send("no"), Err(Error::Stopped)));
    assert!(matches!(d.engine.create_invite(), Err(Error::Stopped)));
    assert!(d.engine.to_dial().unwrap().is_empty());
    d = d.restart();
    assert_eq!(d.engine.stopped(), Some(Stopped::Retired));
    assert_eq!(d.texts(), ["before"]);

    let mut new = restore(&to, 9);
    assert!(new.texts().contains(&"before".into()));
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert_together(&[&a, &b, &c, &new]);
    assert_eq!(a.texts(), ["before"]);

    // The old one only hears of it once it goes on.
    d.engine.use_this_copy().unwrap();
    assert_eq!(d.engine.stopped(), None);
    d.say("unheard");
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(d.engine.stopped(), Some(Stopped::Replaced));
    assert!(matches!(d.engine.send("no"), Err(Error::Stopped)));
    d = d.restart();
    assert_eq!(d.engine.stopped(), Some(Stopped::Replaced));
    assert!(d.texts().contains(&"before".into()));

    // And then may take its place again, which stops the other.
    d.engine.use_this_copy().unwrap();
    assert!(d.engine.is_moving());
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c, &d]);
    d.say("back here");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert_eq!(new.engine.stopped(), Some(Stopped::Replaced));
    assert!(a.texts().contains(&"back here".into()));
    let moves = a.engine.new_moves().unwrap();
    assert_eq!((moves.len(), moves[0].number), (1, 2));
}

#[test]
fn the_old_copy_can_go_on_if_the_new_one_never_came() {
    let [mut a, mut b, mut c, mut d] = four();
    let to = file(&d);
    d.engine.move_away(&to, PHRASE).unwrap();
    a.say("meanwhile");
    d.engine.use_this_copy().unwrap();
    d.say("still here");
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c, &d]);
    assert_eq!(a.texts(), d.texts());
    assert!(a.engine.new_moves().unwrap().is_empty());
}

#[test]
fn of_two_copies_from_one_backup_only_one_counts() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    let (mut one, mut two) = (restore(&backup, 8), restore(&backup, 9));
    settle(&mut [&mut a, &mut b, &mut c, &mut one, &mut two]);
    let size = a.engine.step_ids().unwrap().len();
    let left = [&one, &two].map(|p| p.engine.stopped());
    assert!(left.contains(&None) && left.contains(&Some(Stopped::Replaced)));
    // They do not take turns for ever.
    settle(&mut [&mut a, &mut b, &mut c, &mut one, &mut two]);
    assert_eq!(a.engine.step_ids().unwrap().len(), size);
    let winner = if left[0].is_none() { one } else { two };
    assert_together(&[&a, &b, &c, &winner]);
}

/// The PC that was thought lost is switched on again, and a second restore comes long after the first.
#[test]
fn an_older_copy_never_takes_over_by_itself() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    let mut new = restore(&backup, 9);
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    settle(&mut [&mut a, &mut b, &mut c, &mut new, &mut d]);
    assert_eq!(d.engine.stopped(), Some(Stopped::Replaced));
    assert!(new.engine.is_current());

    let mut late = restore(&backup, 7);
    assert!(late.engine.is_moving(), "it cannot know yet");
    settle(&mut [&mut a, &mut b, &mut c, &mut new, &mut late]);
    assert_eq!(late.engine.stopped(), Some(Stopped::Replaced));
    assert!(new.engine.is_current());
    late.engine.use_this_copy().unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut new, &mut late]);
    assert_eq!(new.engine.stopped(), Some(Stopped::Replaced));
    assert_together(&[&a, &b, &c, &late]);
}

/// Each admin lets in another copy while they are apart. Afterwards one of them counts for everyone.
#[test]
fn a_split_leaves_one_copy() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    let (mut one, mut two) = (restore(&backup, 8), restore(&backup, 9));
    settle(&mut [&mut b, &mut one]);
    settle(&mut [&mut c, &mut two]);
    assert!(one.engine.is_current() && two.engine.is_current());
    one.say("from one");
    two.say("from two");
    meet(&mut [&mut b, &mut one]);
    meet(&mut [&mut c, &mut two]);
    for _ in 0..2 {
        settle(&mut [&mut a, &mut b, &mut c, &mut one, &mut two]);
    }
    let left = [&one, &two].map(|p| p.engine.stopped());
    assert!(left.contains(&None) && left.contains(&Some(Stopped::Replaced)));
    let (winner, said) = match left[0] {
        None => (one, "from one"),
        _ => (two, "from two"),
    };
    assert_together(&[&a, &b, &c, &winner]);
    // Only the copy that wrote something during a split can send it again, and the other has stopped.
    assert!(a.texts().contains(&said.into()));
}

#[test]
fn an_owner_needs_an_admin_to_move() {
    let [mut a, mut b] = [1, 2].map(Peer::new);
    a.engine.create_community().unwrap();
    admit(&mut a, &mut [&mut b]);
    let to = file(&a);
    assert!(a.engine.nobody_could_add_us_back());
    assert!(!b.engine.nobody_could_add_us_back());
    assert!(matches!(
        a.engine.move_away(&to, PHRASE),
        Err(Error::NoAdmin)
    ));
    assert!(!to.exists() && a.engine.stopped().is_none());
    // Their chat can still be kept.
    a.engine.save_backup(&to, PHRASE).unwrap();
    a.engine.set_admins(vec![b.id()]).unwrap();
    assert!(!a.engine.nobody_could_add_us_back());
    sync(&mut [&mut a, &mut b]);
    a.engine.move_away(&to, PHRASE).unwrap();
    let mut new = restore(&to, 9);
    settle(&mut [&mut b, &mut new]);
    assert_together(&[&b, &new]);
    assert_eq!(new.engine.my_rank(), tetherless_core::Rank::OWNER);
    new.engine.set_admins(vec![]).unwrap();
}

/// Dave changed his after the backup too, and the others still have that one.
#[test]
fn a_backup_has_everyones_pictures() {
    let [mut a, mut b, mut c, mut d] = four();
    let [theirs, old, latest] = [0, 100, 200].map(drawn);
    a.engine.set_my_picture(Some(theirs.clone())).unwrap();
    d.engine.set_my_picture(Some(old.clone())).unwrap();
    give_pictures(&a, &mut d);
    give_pictures(&d, &mut a);
    let backup = back_up(&mut d);
    d.engine.clock_offset += 60;
    d.engine.set_my_picture(Some(latest.clone())).unwrap();
    give_pictures(&d, &mut a);

    let mut new = restore(&backup, 9);
    drop(d);
    assert_eq!(seen(&new, &a), Some(theirs), "before anyone is there");
    assert_eq!(new.engine.my_picture().unwrap(), Some(old));
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    give_pictures(&a, &mut new);
    give_pictures(&new, &mut a);
    assert_eq!(new.engine.my_picture().unwrap().as_ref(), Some(&latest));
    assert_eq!(seen(&a, &new), Some(latest));
}

/// Its keys must not be in there, or two copies could encrypt with the same one.
#[test]
fn a_backup_has_no_keys_of_the_group() {
    let [_a, _b, _c, mut d] = four();
    d.say("hello");
    let _invite = d.engine.create_invite();
    let backup = back_up(&mut d);
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::claim(dir.path()).unwrap();
    profile.check_backup(&backup, PHRASE).unwrap();
    assert!(profile.check_backup(&backup, "wrong horse").is_err());
    profile.restore(&backup, PHRASE, None).unwrap();
    drop(profile);
    let db = tetherless_store::open(dir.path(), None).unwrap();
    let count = |table: &str| -> i64 {
        let find = format!("SELECT count(*) FROM \"{table}\"");
        db.query_row(&find, [], |r| r.get(0)).unwrap()
    };
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for table in tables {
        let of_keys = table.starts_with("openmls_") && !table.contains("migrations");
        if of_keys || table == "epochs" || table == "invites" {
            assert_eq!(count(&table), 0, "{table}");
        }
    }
    assert!(count("posts") > 0 && count("steps") > 0);
}

/// Someone who adds a note of the engine's has to say here whether it belongs in a backup.
#[test]
fn every_note_is_known_to_be_in_a_backup_or_not() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    d.engine.set_my_name("Dave").unwrap();
    d.engine.set_my_picture(Some(drawn(0))).unwrap();
    a.engine.remove(c.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.say("hello");
    d.engine.expire().unwrap();
    d.engine.endpoint_secret().unwrap();
    d.engine.heard_someone().unwrap();
    d.engine.note_presence(&[a.id()].into()).unwrap();
    back_up(&mut d);
    let mut left: BTreeSet<String> = BTreeSet::new();
    for p in [&a, &b, &c, &d] {
        let notes = p.engine.notes().unwrap();
        left.extend(notes.into_iter().filter(|n| !n.1).map(|n| n.0));
    }
    let meant = [
        "back_at",
        "clock_back",
        "clock_denied",
        "clock_wait",
        "encrypted",
        "group",
        "joining",
        "old_copy",
        "place",
        "quiet",
        "retired",
        "signed",
        "stays",
        "told_at",
    ];
    for name in left {
        assert!(meant.contains(&name.as_str()), "{name}: not decided");
    }
}

#[test]
fn a_newcomer_is_not_told_of_earlier_moves() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    let mut new = restore(&backup, 9);
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    settle(&mut [&mut a, &mut b, &mut c, &mut new, &mut e]);
    assert!(e.engine.new_moves().unwrap().is_empty());
    // But of later ones.
    let to = file(&new);
    new.engine.move_away(&to, PHRASE).unwrap();
    let mut newer = restore(&to, 10);
    settle(&mut [&mut a, &mut b, &mut c, &mut newer, &mut e]);
    assert_eq!(e.engine.new_moves().unwrap().len(), 1);
}

/// Removing someone while their backup waits leaves it as removed as they are.
#[test]
fn a_backup_does_not_undo_a_removal() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    a.engine.remove(d.id()).unwrap();
    let mut new = restore(&backup, 9);
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert!(new.engine.is_removed());
    assert!(!a.engine.roster().unwrap().members().contains(&d.id()));
    // Let in again with an invite, the copy they use then is the one that counts.
    let invite = a.engine.create_invite().unwrap();
    let package = new.engine.start_join(&invite).unwrap();
    let joiner = a.engine.check_join(new.id(), &invite.secret, &package);
    a.engine.admit(vec![joiner.unwrap()]).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert_together(&[&a, &b, &c, &new]);
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(new.engine.is_current());
}

/// Someone gave up on the new PC. What it had asked for must not work later, or a bad admin could use it
/// to lock the owner out.
#[test]
fn a_move_that_was_given_up_cannot_be_used_later() {
    let [mut a, mut b, mut c] = [1, 2, 3].map(Peer::new);
    a.engine.create_community().unwrap();
    admit(&mut a, &mut [&mut b, &mut c]);
    a.engine.set_admins(vec![b.id()]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c]);
    let to = file(&a);
    a.engine.move_away(&to, PHRASE).unwrap();
    let new = restore(&to, 9);
    let request = new.engine.rejoin_requests();
    assert_eq!(request.len(), 1);
    drop(new);
    a.engine.use_this_copy().unwrap();
    // Nobody has to let the owner in.
    a.say("goes on");
    sync(&mut [&mut a, &mut b, &mut c]);
    assert_eq!(b.texts(), ["goes on"]);
    for item in request {
        b.engine.receive(item).unwrap();
    }
    assert!(!b.engine.needs_repair().unwrap());
    give(&b, &mut a);
    assert_eq!(a.engine.stopped(), None);
    assert!(a.engine.is_current());
    a.engine.set_admins(vec![]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c]);
    for p in [&a, &b, &c] {
        assert!(p.engine.new_moves().unwrap().is_empty(), "nobody moved");
    }
    // It can still move after that.
    a.engine.set_admins(vec![b.id()]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c]);
    a.engine.move_away(&to, PHRASE).unwrap();
    let mut new = restore(&to, 9);
    settle(&mut [&mut b, &mut c, &mut new]);
    assert!(new.engine.is_current());
    assert_eq!(b.engine.new_moves().unwrap().len(), 1);
}

/// The same for someone who has to ask an admin, and can write meanwhile.
#[test]
fn a_member_who_gave_up_a_move_goes_on_at_once() {
    let [mut a, mut b, mut c, mut d] = four();
    let to = file(&d);
    d.engine.move_away(&to, PHRASE).unwrap();
    let mut new = restore(&to, 9);
    // Only a friend who cannot let anyone in hears of it.
    meet(&mut [&mut c, &mut new]);
    drop(new);
    d.engine.use_this_copy().unwrap();
    d.say("still here");
    settle(&mut [&mut c, &mut d]);
    assert_eq!(c.texts(), ["still here"]);
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(d.engine.stopped(), None);
    assert!(d.engine.is_current());
    d.say("and still");
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(a.texts(), ["still here", "and still"]);
    assert!(a.engine.roster().unwrap().moved(d.id()).unwrap().stays);
    // It does not go on asking.
    assert!(d.engine.rejoin_requests().is_empty() || !a.engine.needs_repair().unwrap());
}

/// On the losing side of a split, someone can have moved more often than the group then knows.
#[test]
fn an_older_copy_does_not_take_over_after_a_split() {
    let [mut a, mut b, mut c, mut d] = four();
    for i in 0..3 {
        let to = back_up(&mut d);
        let mut next = restore(&to, 20 + i);
        next.engine.clock_offset = d.engine.clock_offset;
        settle(&mut [&mut c, &mut next]);
        assert!(next.engine.is_current());
        d = next;
    }
    // Meanwhile the owner changes something, which counts.
    a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
    for _ in 0..3 {
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    }
    assert!(d.engine.is_current());
    let to = back_up(&mut d);
    let mut new = restore(&to, 30);
    new.engine.clock_offset = d.engine.clock_offset;
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert!(new.engine.is_current());
    settle(&mut [&mut a, &mut b, &mut c, &mut new, &mut d]);
    assert_eq!(new.engine.stopped(), None);
    assert_eq!(d.engine.stopped(), Some(Stopped::Replaced));
}

#[test]
fn it_says_that_it_stopped_once_that_could_be_saved() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    let mut new = restore(&backup, 9);
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    d.engine.take_events();
    d.engine.never_wait_for_others().unwrap();
    // Someone else reads the database at that moment, so nothing can be saved.
    let other = tetherless_store::open(d.dir.path(), None).unwrap();
    other.execute_batch("BEGIN").unwrap();
    let _: i64 = other
        .query_row("SELECT count(*) FROM meta", [], |r| r.get(0))
        .unwrap();
    let have = d.engine.step_ids().unwrap();
    for item in a.engine.steps_missing_from(&have).unwrap() {
        let _ = d.engine.receive(item);
    }
    assert!(!d.engine.take_events().contains(&Event::Stopped));
    other.execute_batch("COMMIT").unwrap();
    drop(other);
    give(&a, &mut d);
    assert_eq!(d.engine.stopped(), Some(Stopped::Replaced));
    assert!(d.engine.take_events().contains(&Event::Stopped));
}

/// Using an invite on a PC is a choice for that PC.
#[test]
fn someone_can_be_invited_back_on_the_old_pc() {
    for deleted in [false, true] {
        let [mut a, mut b, mut c, mut d] = four();
        let backup = back_up(&mut d);
        let mut new = restore(&backup, 9);
        settle(&mut [&mut a, &mut b, &mut c, &mut new]);
        a.engine.remove(d.id()).unwrap();
        settle(&mut [&mut a, &mut b, &mut c, &mut new, &mut d]);
        assert!(new.engine.is_removed() && d.engine.is_removed());
        assert_eq!(d.engine.stopped(), None, "it can take an invite");
        if deleted {
            d.engine.delete_group().unwrap();
        }
        let invite = a.engine.create_invite().unwrap();
        let package = d.engine.start_join(&invite).unwrap();
        let joiner = a.engine.check_join(d.id(), &invite.secret, &package);
        a.engine.admit(vec![joiner.unwrap()]).unwrap();
        give(&a, &mut d);
        assert_eq!(d.engine.stopped(), None, "deleted first: {deleted}");
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!(d.engine.is_current() && d.engine.is_in());
        settle(&mut [&mut a, &mut b, &mut c, &mut d, &mut new]);
        assert_eq!(new.engine.stopped(), Some(Stopped::Replaced));
        assert!(d.engine.is_current());
    }
}

/// The one admin that this PC knew may be gone by now, and it cannot hear of that while it is stopped.
#[test]
fn an_owner_can_take_their_profile_back_once_there_is_an_admin() {
    let [mut a, mut b, ..] = four();
    let backup = back_up(&mut a);
    let mut new = restore(&backup, 9);
    settle(&mut [&mut b, &mut new]);
    new.engine.set_admins(vec![]).unwrap();
    meet(&mut [&mut a, &mut b, &mut new]);
    assert_eq!(a.engine.stopped(), Some(Stopped::Replaced));

    a.engine.use_this_copy().unwrap();
    settle(&mut [&mut a, &mut b, &mut new]);
    assert!(a.engine.is_moving() && new.engine.is_current());
    assert!(a.engine.nobody_could_add_us_back());
    new.engine.set_admins(vec![b.id()]).unwrap();
    settle(&mut [&mut b, &mut new, &mut a]);
    assert!(a.engine.is_current() && a.engine.stopped().is_none());
    assert_eq!(new.engine.stopped(), Some(Stopped::Replaced));
}

/// What they chose goes with them, and so does what others asked for.
#[test]
fn someone_who_is_leaving_goes_on_leaving_from_a_backup() {
    for keep in [true, false] {
        let [mut a, mut b, mut c, mut d] = with_one_admin();
        a.say("hello");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        c.engine.leave(true).unwrap();
        give(&c, &mut d);
        assert!(d.engine.is_leaving(c.id()));
        d.engine.leave(keep).unwrap();
        assert!(!d.engine.is_unused(), "nobody has heard of it yet");
        if keep {
            let have = d.engine.leaves();
            d.engine.others_have_leaves(&have).unwrap();
            // They used an invite, and then closed the app.
            let invite = a.engine.create_invite().unwrap();
            d.engine.start_join(&invite).unwrap();
        }
        let mut new = restore(&back_up(&mut d), 9);
        drop(d);
        let notes = new.engine.notes().unwrap();
        assert_eq!(keep, notes.contains(&("chose_to_join".into(), true)));
        assert!(new.engine.is_leaving(c.id()));
        let parting = new.engine.parting().unwrap().unwrap();
        assert_eq!(
            (parting.keep, parting.told, parting.done),
            (keep, keep, false)
        );
        assert!(new.engine.stopped().is_none());
        settle(&mut [&mut a, &mut b, &mut c, &mut new]);
        for who in [&c, &new] {
            assert!(!a.engine.is_member(who.id()));
            assert!(who.engine.parting().unwrap().unwrap().done);
        }
        assert_eq!(new.texts().len(), usize::from(keep));
        // That they were told has to be in there too, for someone whom a split left out.
        assert!(new.engine.parting().unwrap().unwrap().told);
        new.engine.delete_when_due(true).unwrap();
        assert_eq!(new.engine.is_unused(), !keep);
    }
}

#[test]
fn someone_who_is_coming_back_goes_on_with_that_from_a_backup() {
    for keep in [true, false] {
        for leaves_again in [true, false] {
            let [mut a, mut b, mut c, mut d] = four();
            a.say("hello");
            sync(&mut [&mut a, &mut b, &mut c, &mut d]);
            d.engine.leave(keep).unwrap();
            d.engine.come_back().unwrap();
            for item in d.engine.rejoin_requests() {
                a.engine.receive(item).unwrap();
            }
            let mut new = restore(&back_up(&mut d), 9);
            drop(d);
            assert!(new.engine.is_coming_back());
            if leaves_again {
                // That makes what the old copy asked for void, so its keys have to be in there.
                new.engine.leave(true).unwrap();
                give(&new, &mut a);
                assert!(a.engine.is_leaving(new.id()));
                a.engine.repair().unwrap();
                assert!(!a.engine.is_member(new.id()));
                continue;
            }
            settle(&mut [&mut a, &mut b, &mut c, &mut new]);
            assert_together(&[&a, &b, &c, &new]);
            assert_eq!(new.texts().len(), usize::from(keep), "deleted for good");
        }
    }
}

#[test]
fn a_backup_from_before_they_left_does_not_let_them_in_again() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    d.engine.leave(true).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!a.engine.is_member(d.id()));
    let mut new = restore(&backup, 9);
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert!(!a.engine.is_member(new.id()));
    assert!(new.engine.is_removed() && new.engine.stopped().is_none());
    // An invite still works, as for anyone else.
    let invite = a.engine.create_invite().unwrap();
    let package = new.engine.start_join(&invite).unwrap();
    let joiner = a.engine.check_join(new.id(), &invite.secret, &package);
    a.engine.admit(vec![joiner.unwrap()]).unwrap();
    give(&a, &mut new);
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert_together(&[&a, &b, &c, &new]);
}

/// The request says only which copy counts, so it is no change of mind.
#[test]
fn someone_who_gave_up_a_move_can_leave() {
    let [mut a, mut b, mut c, mut d] = four();
    let to = file(&d);
    d.engine.move_away(&to, PHRASE).unwrap();
    d.engine.use_this_copy().unwrap();
    let asked = d.engine.rejoin_requests();
    assert_eq!(asked.len(), 1);
    for item in asked {
        a.engine.receive(item).unwrap();
    }
    d.engine.leave(true).unwrap();
    give(&d, &mut a);
    a.engine.repair().unwrap();
    assert!(!a.engine.is_member(d.id()));
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(d.engine.parting().unwrap().unwrap().done);
}

/// They had left on the old PC, and then put a backup back. Only one of the two can count.
#[test]
fn a_copy_that_was_replaced_does_not_go_on_leaving() {
    for keep in [true, false] {
        let [mut a, mut b, mut c, mut d] = four();
        a.say("hello");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        let backup = back_up(&mut d);
        d.engine.leave(keep).unwrap();
        let mut new = restore(&backup, 9);
        settle(&mut [&mut a, &mut b, &mut c, &mut new]);
        assert_together(&[&a, &b, &c, &new]);
        settle(&mut [&mut a, &mut b, &mut c, &mut new, &mut d]);
        assert_eq!(d.engine.stopped(), Some(Stopped::Replaced));
        assert!(a.engine.is_member(d.id()) && !a.engine.is_leaving(d.id()));
        assert!(matches!(d.engine.send("no"), Err(Error::Stopped)));

        d.engine.use_this_copy().unwrap();
        assert!(!d.engine.has_left());
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert_together(&[&a, &b, &c, &d]);
        assert_eq!(d.texts().len(), usize::from(keep));
        settle(&mut [&mut a, &mut b, &mut c, &mut new]);
        assert!(matches!(new.engine.leave(true), Err(Error::Stopped)));
        assert!(a.engine.is_member(d.id()) && !a.engine.is_leaving(d.id()));
    }
}

/// They were let in on another PC just before. Their app gives up if this takes a minute.
#[test]
fn an_invite_works_at_once_for_someone_who_moved_lately() {
    for leaves in [false, true] {
        let [mut a, mut b, mut c, mut d] = four();
        let backup = back_up(&mut d);
        let mut new = restore(&backup, 9);
        settle(&mut [&mut b, &mut c, &mut new, &mut a]);
        let mut again = restore(&backup, 8);
        let mut old = restore(&backup, 7);
        meet(&mut [&mut a, &mut old]);
        old.engine.use_this_copy().unwrap();
        meet(&mut [&mut a, &mut old]);
        a.engine.repair().unwrap();
        meet(&mut [&mut a, &mut old]);
        assert!(old.engine.is_current());
        if leaves {
            old.engine.leave(true).unwrap();
            give(&old, &mut a);
            let invite = a.engine.create_invite().unwrap();
            old.engine.start_join(&invite).unwrap();
            old.engine.come_back().unwrap();
            a.engine.expect_back(old.id());
            again = old;
        } else {
            a.engine.remove(old.id()).unwrap();
            let invite = a.engine.create_invite().unwrap();
            let package = again.engine.start_join(&invite).unwrap();
            let joiner = a.engine.check_join(again.id(), &invite.secret, &package);
            a.engine.admit(vec![joiner.unwrap()]).unwrap();
            give(&a, &mut again);
        }
        meet(&mut [&mut a, &mut again]);
        assert!(a.engine.needs_repair().unwrap(), "left: {leaves}");
        a.engine.repair().unwrap();
        give(&a, &mut again);
        assert!(again.engine.is_current());
    }
}

/// Days on which this person's app is open.
fn open_for(p: &mut Peer, days: u64) {
    for _ in 0..2 * days {
        p.engine.clock_offset += DAY / 2;
        p.engine.expire().unwrap();
    }
}

/// Nobody carries it any more by then, so only the new PC can send it.
#[test]
fn what_waits_for_a_friend_goes_on_waiting_on_another_pc() {
    let [mut a, mut b, mut c, mut d] = four();
    d.say("nobody was there");
    open_for(&mut d, 9);
    let mut new = restore(&back_up(&mut d), 9);
    for p in [&mut a, &mut b, &mut c, &mut new] {
        p.engine.clock_offset = d.engine.clock_offset;
        p.engine.compare_clocks(&[d.engine.now()]).unwrap();
    }
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert!(new.engine.is_current() && a.texts().is_empty());
    new.engine.send_waiting().unwrap();
    meet(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert_eq!(a.texts(), ["nobody was there"]);
}

/// What friends wrote after the backup usually comes back, but not after weeks.
#[test]
fn an_old_backup_says_from_when_messages_are_missing() {
    let [mut a, mut b, mut c, mut d] = four();
    a.say("before");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.heard_someone().unwrap();
    let backup = back_up(&mut d);
    a.say("after the backup");
    sync(&mut [&mut a, &mut b, &mut c]);
    for post in a.engine.unconfirmed_posts().unwrap() {
        a.confirmed(post);
    }
    for p in [&mut a, &mut b, &mut c] {
        open_for(p, 20);
    }
    c.say("lately");
    sync(&mut [&mut a, &mut b, &mut c]);
    let mut new = restore(&backup, 9);
    new.engine.clock_offset = a.engine.clock_offset;
    new.engine.compare_clocks(&[a.engine.now()]).unwrap();
    new.engine.heard_someone().unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut new]);
    assert_eq!(new.texts(), ["before", "lately"]);
    let missed = new.engine.missed().unwrap();
    assert_eq!(missed.len(), 1);
    assert_eq!(missed[0].0, ChannelId::GENERAL);
}

/// Its date would say that the other copy's PC was on.
#[test]
fn a_copy_that_has_stopped_does_not_say_that_it_is_here_or_ask_about_others() {
    let [mut a, mut b, _c, d] = with_one_admin();
    for _ in 0..92 {
        for p in [&mut a, &mut b] {
            open_for(p, 1);
            p.engine.heard_someone().unwrap();
        }
        meet(&mut [&mut a, &mut b]);
        a.engine.note_presence(&[b.id()].into()).unwrap();
        b.engine.note_presence(&[a.id()].into()).unwrap();
    }
    assert!(a.engine.quiet_members().contains(&d.id()));
    a.engine.move_away(&file(&a), PHRASE).unwrap();
    assert!(a.engine.quiet_members().is_empty());
    assert!(matches!(a.engine.still_here(d.id()), Err(Error::Stopped)));
    a.engine.take_outbox();
    open_for(&mut a, 9);
    a.engine.send_waiting().unwrap();
    a.engine.note_presence(&BTreeSet::new()).unwrap();
    assert!(a.engine.take_outbox().is_empty());
}

/// The marks in a profile's folder, without the lock files beside them. Windows lets nobody write to
/// those while the profile is open.
fn mark_files(p: &Peer) -> Vec<PathBuf> {
    let all = std::fs::read_dir(p.dir.path().join("marks")).unwrap();
    let all = all.map(|f| f.unwrap().path());
    let marks: Vec<_> = all.filter(|f| f.metadata().unwrap().len() == 8).collect();
    assert!(!marks.is_empty());
    marks
}

/// Opens a backup on the PC it came from, after the profile there was deleted. Its mark stays.
fn restore_at_home(backup: &std::path::Path, from: Peer, endpoint: u8) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::claim(dir.path()).unwrap();
    profile.restore(backup, PHRASE, None).unwrap();
    drop(profile);
    let marks = dir.path().join("marks");
    std::fs::create_dir(&marks).unwrap();
    for mark in mark_files(&from) {
        std::fs::copy(&mark, marks.join(mark.file_name().unwrap())).unwrap();
    }
    let mut engine = open(&dir);
    engine.set_address([endpoint; 32], RELAY.into()).unwrap();
    Peer {
        started: Instant::now(),
        engine,
        dir,
    }
}

fn assert_can_send(p: &mut Peer) {
    assert!(p.engine.is_current() && !p.engine.is_old_copy());
    p.engine.take_outbox();
    p.engine.send("back").unwrap();
    let out = p.engine.take_outbox();
    assert!(out.iter().any(|i| matches!(i, Item::Post { .. })));
    assert!(!p.engine.cannot_send());
}

/// The owner, an admin and a member.
#[test]
fn a_backup_restored_on_the_same_pc_is_let_in() {
    for who in [0, 1, 3] {
        let mut group = four();
        let backup = back_up(&mut group[who]);
        let from = std::mem::replace(&mut group[who], Peer::new(9));
        group[who] = restore_at_home(&backup, from, 14);
        let p = &mut group[who];
        assert!(p.engine.is_old_copy());
        // It asks to be let in.
        assert!(!p.engine.take_outbox().is_empty() && !p.engine.cannot_send());
        settle(&mut group.each_mut());
        assert_can_send(&mut group[who]);
        let p = std::mem::replace(&mut group[who], Peer::new(9));
        assert_can_send(&mut p.restart());
    }
}

#[test]
fn someone_who_restored_a_backup_can_be_invited_after_a_removal() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    let mut d = restore_at_home(&backup, d, 14);
    a.engine.remove(d.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!d.engine.is_member(d.id()));
    let invite = a.engine.create_invite().unwrap();
    let package = d.engine.start_join(&invite).unwrap();
    let ready = a.engine.check_join(d.id(), &invite.secret, &package);
    a.engine.admit(vec![ready.unwrap()]).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_can_send(&mut d);
}

fn lose_marks(p: &Peer) {
    for mark in mark_files(p) {
        std::fs::remove_file(mark).unwrap();
    }
}

/// Windows can lose what is written outside the profile, before or after an admin's app saw the request.
#[test]
fn a_restored_backup_is_let_in_once_also_if_its_mark_is_lost() {
    for asked_first in [false, true] {
        let [mut a, mut b, mut c, mut d] = four();
        let backup = back_up(&mut d);
        let d = restore_at_home(&backup, d, 14);
        if asked_first {
            give(&d, &mut a);
        }
        let known = number(&d, "old_copy");
        lose_marks(&d);
        let mut d = d.restart();
        assert!(d.engine.is_old_copy());
        d.engine.set_address([14; 32], RELAY.into()).unwrap();
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert_can_send(&mut d);
        assert!(number(&d, "encrypted") > known);
        assert_can_send(&mut d.restart());
    }
}

#[test]
fn a_backup_restored_on_the_same_pc_can_take_over_again() {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    let mut other = restore(&backup, 15);
    let mut home = restore_at_home(&backup, d, 14);
    settle(&mut [&mut a, &mut b, &mut c, &mut other]);
    assert!(other.engine.is_current());
    home.engine.clock_offset = a.engine.clock_offset;
    give_steps(&a, &mut home);
    assert!(home.engine.stopped().is_some());
    home.engine.use_this_copy().unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut home]);
    assert_can_send(&mut home);
}

fn number(p: &Peer, name: &str) -> u64 {
    let db = tetherless_store::open(p.dir.path(), None).unwrap();
    let get = "SELECT value FROM meta WHERE name = ?1";
    let value: Vec<u8> = db.query_row(get, [name], |r| r.get(0)).unwrap();
    u64::from_le_bytes(value.try_into().unwrap())
}

fn set_number(p: &Peer, name: &str, to: u64) {
    let db = tetherless_store::open(p.dir.path(), None).unwrap();
    let set = "INSERT OR REPLACE INTO meta VALUES (?1, ?2)";
    db.execute(set, params![name, to.to_le_bytes()]).unwrap();
}

/// Dave's old PC after his profile went on elsewhere, and the group.
fn replaced() -> ([Peer; 3], Peer) {
    let [mut a, mut b, mut c, mut d] = four();
    let backup = back_up(&mut d);
    let mut other = restore(&backup, 15);
    settle(&mut [&mut a, &mut b, &mut c, &mut other]);
    d.engine.clock_offset = a.engine.clock_offset;
    give_steps(&a, &mut d);
    assert!(d.engine.stopped().is_some());
    ([a, b, c], d)
}

/// The mark was lost, but the profile still knows that a newer one had got further.
#[test]
fn a_copy_that_is_used_again_keeps_the_highest_count_it_knows() {
    let (_group, d) = replaced();
    let newer = number(&d, "encrypted") + 7;
    set_number(&d, "old_copy", newer);
    let mut d = d.restart();
    d.engine.use_this_copy().unwrap();
    assert_eq!(number(&d, "old_copy"), newer);
}

/// The mark went back to between the two, so a copy from in between must not look good again.
#[test]
fn an_old_copy_keeps_the_highest_count_it_knows_if_the_mark_goes_back() {
    let [_a, _b, _c, d] = four();
    let count = number(&d, "encrypted");
    set_number(&d, "old_copy", count + 100);
    for mark in mark_files(&d) {
        std::fs::write(mark, (count + 10).to_le_bytes()).unwrap();
    }
    let d = d.restart();
    assert_eq!(number(&d, "old_copy"), count + 100);
    assert!(marks(&d).contains(&(count + 100).to_le_bytes().to_vec()));
}

/// Earlier versions could note a count from before the last messages.
#[test]
fn fresh_keys_do_not_set_the_count_back() {
    let ([mut a, mut b, mut c], mut d) = replaced();
    d.engine.use_this_copy().unwrap();
    let count = number(&d, "encrypted");
    set_number(&d, "encrypted", count + 50);
    let mut d = d.restart();
    d.engine.set_address([16; 32], RELAY.into()).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(number(&d, "encrypted") >= count + 50);
    assert_can_send(&mut d);
}
