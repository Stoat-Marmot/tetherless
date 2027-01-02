use proptest::prelude::*;
use tetherless_core::{Change, Header, HeaderId, InsertError, Log, Moved};
use tetherless_crypto::{Error, Identity, Invite, InviteSecret, Side, Verifier, safety_number};

#[test]
fn real_signatures_drive_the_community_log() {
    let check = Verifier::new().unwrap();
    let (owner, friend) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let first = owner
        .sign_header(Header::first(owner.id(), [0; 32]))
        .unwrap();
    let mut log = Log::new(first, &check).unwrap();
    let add = Header::child(
        log.community(),
        owner.id(),
        vec![Change::Add(friend.id())],
        [1; 32],
    );

    // Signed by the wrong person, then altered after signing.
    let forged = friend.sign_header(add.clone()).unwrap();
    assert_eq!(log.insert(forged, &check), Err(InsertError::BadSignature));
    let mut altered = owner.sign_header(add.clone()).unwrap();
    altered.header.commit = [2; 32];
    assert_eq!(log.insert(altered, &check), Err(InsertError::BadSignature));

    let good = owner.sign_header(add).unwrap();
    println!("signed header: {} bytes", good.encode().len());
    log.insert(good, &check).unwrap();
    assert!(log.roster().members().contains(&friend.id()));
}

#[test]
fn connection_proofs_cannot_be_reused() {
    let check = Verifier::new().unwrap();
    let alice = Identity::generate().unwrap();
    let proof = alice.prove_connection(Side::Dialler, &[1; 32]).unwrap();
    assert_eq!(
        check.check_connection(&proof, Side::Dialler, &[1; 32]),
        Ok(alice.id())
    );
    // Relayed onto another connection, or reflected back to its sender.
    let bad = Err(Error::BadSignature);
    assert_eq!(check.check_connection(&proof, Side::Dialler, &[2; 32]), bad);
    assert_eq!(
        check.check_connection(&proof, Side::Listener, &[1; 32]),
        bad
    );
}

/// Otherwise anyone could have a member's keys replaced with their own.
#[test]
fn a_request_to_be_added_back_cannot_be_forged_or_changed() {
    let check = Verifier::new().unwrap();
    let [alice, mallory] = [(); 2].map(|()| Identity::generate().unwrap());
    let (tip, keys) = (HeaderId([1; 32]), vec![2; 40]);
    let real = alice.sign_rejoin(tip, keys.clone()).unwrap();
    assert!(check.check_rejoin(&real, None));
    assert_eq!(real.member(), alice.id());

    let mut later = real.clone();
    later.request.tip = HeaderId([3; 32]);
    assert!(!check.check_rejoin(&later, None), "for another step");
    let mut other_keys = real.clone();
    other_keys.key_package[0] ^= 1;
    assert!(!check.check_rejoin(&other_keys, None), "with other keys");

    let forged = mallory.sign_rejoin(tip, keys).unwrap();
    let mut mixed = real.clone();
    mixed.request.signature = forged.request.signature;
    assert_eq!(mixed.member(), alice.id());
    assert!(!check.check_rejoin(&mixed, None), "signed by someone else");
}

/// Otherwise a move could be passed on as an ordinary request, and nobody would hear of it.
#[test]
fn a_request_to_move_counts_only_for_that_move() {
    let check = Verifier::new().unwrap();
    let alice = Identity::generate().unwrap();
    let (tip, keys) = (HeaderId([1; 32]), vec![2; 40]);
    let moved = Moved {
        number: 1,
        copy: [5; 16],
        stays: false,
    };
    let real = alice.sign_move(tip, keys.clone(), moved).unwrap();
    assert!(check.check_rejoin(&real, Some(moved)));
    assert!(!check.check_rejoin(&real, None), "as an ordinary one");
    let next = Moved { number: 2, ..moved };
    assert!(!check.check_rejoin(&real, Some(next)), "another number");
    let other = Moved {
        copy: [6; 16],
        ..moved
    };
    assert!(!check.check_rejoin(&real, Some(other)), "another copy");
    let stays = Moved {
        stays: true,
        ..moved
    };
    assert!(!check.check_rejoin(&real, Some(stays)), "the one it has");
    let plain = alice.sign_rejoin(tip, keys).unwrap();
    assert!(!check.check_rejoin(&plain, Some(moved)), "not a move");
}

#[test]
fn safety_numbers_match_only_for_the_same_pair() {
    let [a, b, c] = [(); 3].map(|()| Identity::generate().unwrap().id());
    let number = safety_number(a, b);
    assert_eq!(number, safety_number(b, a));
    assert_ne!(number, safety_number(a, c));
    assert_eq!(number.chars().filter(char::is_ascii_digit).count(), 60);
}

fn invite() -> Invite {
    let inviter = Identity::generate().unwrap();
    Invite {
        community: HeaderId([7; 32]),
        inviter: inviter.id(),
        relay_only_endpoint: [8; 32],
        relay_url: "https://relay.example/".into(),
        expires: 1000,
        secret: InviteSecret::generate().unwrap(),
    }
}

#[test]
fn invites_round_trip_and_hide_their_secret() {
    let one = invite();
    let text = one.to_text();
    println!("invite: {} characters", text.len());
    let back = Invite::from_text(&format!("  {text}\n")).unwrap();
    assert_eq!(back, one);
    assert_eq!(back.secret.fingerprint(), one.secret.fingerprint());
    assert_ne!(invite().secret, one.secret);
    assert!(!one.is_expired(999) && one.is_expired(1000));
    assert!(format!("{one:?}").contains("InviteSecret(hidden)"));

    let mut plain = one;
    plain.relay_url = "http://relay.example/".into();
    assert_eq!(Invite::from_text(&plain.to_text()), Err(Error::BadInvite));
}

proptest! {
    #[test]
    fn invite_parsing_never_panics(text in ".{0,300}", cut in 0usize..200) {
        let _ = Invite::from_text(&text);
        let _ = Invite::from_text(&format!("tetherless0:{text}"));
        let good = invite().to_text();
        prop_assert!(Invite::from_text(&good[..cut.min(good.len() - 1)]).is_err());
    }
}

/// A newer app's invite must not look broken, and must not be shown to others either.
#[test]
fn an_invite_from_a_newer_version_is_recognised() {
    for text in ["tetherless1:abc", " tetherless27:anything at all"] {
        assert_eq!(Invite::from_text(text), Err(Error::NewerInvite), "{text}");
        assert!(Invite::may_be_in(&format!("look: tetherless {text}")));
    }
    for text in [
        "tetherless:abc",
        "tetherlessX:abc",
        "tetherless1",
        "tetherless0:abc!",
    ] {
        assert_eq!(Invite::from_text(text), Err(Error::BadInvite), "{text}");
    }
    assert!(!Invite::may_be_in(
        "tetherless: a chat app, and tetherless 1:0"
    ));
}
