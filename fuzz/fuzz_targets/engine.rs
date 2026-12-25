#![no_main]
//! Damaged steps and messages, given to a member's app.

use std::cell::RefCell;

use libfuzzer_sys::fuzz_target;
use tetherless_client::Item;
use tetherless_fuzz::{Community, damage};

/// Start again after this many, since every damaged message is stored.
const EACH: usize = 1_000;

thread_local! {
    static NOW: RefCell<(usize, Option<Community>)> = const { RefCell::new((0, None)) };
}

fuzz_target!(|data: &[u8]| {
    let [which, half, rest @ ..] = data else {
        return;
    };
    NOW.with_borrow_mut(|(count, community)| {
        if count.is_multiple_of(EACH) {
            *community = None;
        }
        *count += 1;
        let community = community.get_or_insert_default();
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
        };
        let member = &mut community.member;
        let (tip, texts) = (member.log_tip(), member.messages().unwrap().len());
        if let Err(e) = member.receive(item) {
            assert!(!e.is_storage(), "{e}");
        }
        member.take_outbox();
        member.take_events();
        // Nobody can change the group, or write a message, by damaging what others wrote.
        assert_eq!(member.log_tip(), tip);
        assert_eq!(member.messages().unwrap().len(), texts);
        assert!(member.is_current());
    });
});
