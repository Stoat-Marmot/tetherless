#![no_main]
//! A picture that a member signed, so only reading it can show that it is damaged. Also the files
//! that people choose theirs from, which can come from anywhere.

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use tetherless_client::picture::{MAX_BYTES, is_sound, make, open, redraw};
use tetherless_fuzz::{ICON, WHOLE, damage};

static REAL: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let preview = open(ICON).unwrap();
    let sent = make(&preview, WHOLE).unwrap();
    assert!(is_sound(&sent));
    vec![sent, ICON.to_vec()]
});

fuzz_target!(init: LazyLock::force(&REAL), |data: &[u8]| {
    let bytes = damage(data, &REAL);
    if let Ok(shown) = redraw(&bytes) {
        assert!(bytes.len() <= MAX_BYTES && is_sound(&shown));
    }
    if let Ok(preview) = open(&bytes) {
        assert!(is_sound(&make(&preview, WHOLE).unwrap()));
    }
});
