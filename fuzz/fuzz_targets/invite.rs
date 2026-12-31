#![no_main]
//! Invite text that somebody pasted.

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use tetherless_crypto::Invite;
use tetherless_fuzz::{Community, damage};

static REAL: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| Community::new().invites);

fuzz_target!(init: LazyLock::force(&REAL), |data: &[u8]| {
    let bytes = damage(data, &REAL);
    if let Ok(invite) = Invite::from_text(&String::from_utf8_lossy(&bytes)) {
        assert!(Invite::from_text(&invite.to_text()).is_ok());
    }
});
