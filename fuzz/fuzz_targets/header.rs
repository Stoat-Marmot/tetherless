#![no_main]
//! Signed steps in the community log.

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use tetherless_core::{SignedHeader, Step};
use tetherless_fuzz::{Community, damage};

static REAL: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| Community::new().steps);

fuzz_target!(init: LazyLock::force(&REAL), |data: &[u8]| {
    let bytes = damage(data, &REAL);
    if let Some(header) = SignedHeader::decode(&bytes) {
        // Two encodings of one step would give it two IDs.
        assert_eq!(header.encode(), bytes);
        assert!(matches!(Step::read(&bytes), Some(Step::Known(_))));
    } else if let Some(step) = Step::read(&bytes) {
        assert!(!matches!(step, Step::Known(_)), "one or the other");
    }
});
