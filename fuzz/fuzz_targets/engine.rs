#![no_main]
//! Damaged steps and messages, given to a member's app.

use std::{
    cell::RefCell,
    mem::ManuallyDrop,
    time::{Duration, Instant},
};

use libfuzzer_sys::fuzz_target;
use tetherless_client::Item;
use tetherless_fuzz::{Community, damage};

/// Start again after this many, since every damaged message is stored.
const EACH: usize = 1_000;
/// Longest one item may take. Building a community can take nearly as long on GitHub, so
/// `run.sh` allows more for the whole try.
const LIMIT: Duration = Duration::from_secs(10);

thread_local! {
    // The last one is never closed. That would happen after OpenSSL has shut down, and crash.
    static NOW: RefCell<(usize, Option<ManuallyDrop<Community>>)> =
        const { RefCell::new((0, None)) };
}

fuzz_target!(|data: &[u8]| {
    let [which, half, rest @ ..] = data else {
        return;
    };
    NOW.with_borrow_mut(|(count, community)| {
        if count.is_multiple_of(EACH) {
            drop(community.take().map(ManuallyDrop::into_inner));
        }
        *count += 1;
        let community = community.get_or_insert_with(|| ManuallyDrop::new(Community::new()));
        let real = &community.items[usize::from(*which) % community.items.len()];
        let item = match real.clone() {
            Item::Step { signed, payload } if half % 2 == 0 => Item::Step {
                signed: damage(rest, &[signed]),
                payload,
            },
            Item::Step { signed, payload } => Item::Step {
                signed,
                payload: payload.map(|p| damage(rest, &[p])),
            },
            Item::Post { step, body } => Item::Post {
                step,
                body: damage(rest, &[body]),
            },
            Item::Rejoin(mut request) => {
                request.key_package = damage(rest, &[request.key_package]);
                Item::Rejoin(request)
            }
            Item::Move(mut request, mut moved) => {
                if half % 2 == 0 {
                    request.key_package = damage(rest, &[request.key_package]);
                } else {
                    moved.number = moved.number.wrapping_add(rest.len() as u64 + 1);
                }
                Item::Move(request, moved)
            }
            Item::Address(signed) => {
                let bytes = postcard::to_allocvec(&signed).unwrap();
                match postcard::from_bytes(&damage(rest, &[bytes])) {
                    Ok(damaged) => Item::Address(damaged),
                    Err(_) => return,
                }
            }
            Item::Name(signed) => {
                let bytes = postcard::to_allocvec(&signed).unwrap();
                match postcard::from_bytes(&damage(rest, &[bytes])) {
                    Ok(damaged) => Item::Name(damaged),
                    Err(_) => return,
                }
            }
            Item::Leave(signed) => {
                let bytes = postcard::to_allocvec(&signed).unwrap();
                match postcard::from_bytes(&damage(rest, &[bytes])) {
                    Ok(damaged) => Item::Leave(damaged),
                    Err(_) => return,
                }
            }
            Item::Picture(signed) => {
                let bytes = postcard::to_allocvec(&signed).unwrap();
                match postcard::from_bytes(&damage(rest, &[bytes])) {
                    Ok(damaged) => Item::Picture(damaged),
                    Err(_) => return,
                }
            }
        };
        // The last step is new to this member, so untouched it rightly changes the group.
        if let (
            Item::Step { signed, payload },
            Item::Step {
                signed: s,
                payload: p,
            },
        ) = (&item, real)
            && (signed, payload) == (s, p)
        {
            return;
        }
        let member = &mut community.member;
        let (tip, texts) = (member.log_tip(), member.messages().unwrap().len());
        let start = Instant::now();
        if let Err(e) = member.receive(item) {
            assert!(!e.is_storage(), "{e}");
        }
        assert!(start.elapsed() < LIMIT, "one item took too long");
        member.take_outbox();
        member.take_events();
        // Nobody can change the group, or write a message, by damaging what others wrote.
        assert_eq!(member.log_tip(), tip);
        assert_eq!(member.messages().unwrap().len(), texts);
        assert!(member.is_current());
    });
});
