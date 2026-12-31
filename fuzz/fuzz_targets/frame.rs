#![no_main]
//! Anything a connected peer sends.

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use tetherless_client::node::reencode;
use tetherless_fuzz::{Community, damage};

static REAL: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let frames = Community::new().frames;
    for frame in &frames {
        assert_eq!(reencode(frame).as_ref(), Some(frame), "not a real frame");
    }
    frames
});

fuzz_target!(init: LazyLock::force(&REAL), |data: &[u8]| {
    if let Some(frame) = reencode(&damage(data, &REAL)) {
        assert!(reencode(&frame).is_some());
    }
});
