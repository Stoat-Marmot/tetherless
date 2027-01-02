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
    // Small ones, so that more can be tried.
    let webp = include_bytes!("../../crates/client/tests/pictures/moving.webp");
    let png = include_bytes!("../../crates/client/tests/pictures/moving.png");
    // Other programs make these, and they use other parts of the library.
    let passes = include_bytes!("../../crates/client/tests/pictures/passes.jpg");
    let print = include_bytes!("../../crates/client/tests/pictures/print.jpg");
    let grey = include_bytes!("../../crates/client/tests/pictures/grey.jpg");
    let pieces = include_bytes!("../../crates/client/tests/pictures/pieces.jpg");
    let others = [&webp[..], png, passes, print, grey, pieces];
    [sent]
        .into_iter()
        .chain(others.map(<[u8]>::to_vec))
        .collect()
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
